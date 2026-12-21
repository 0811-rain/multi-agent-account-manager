//! Open creative studio: workflow project storage, validation, the MCP
//! tool surface (`diehao_studio_*`), Tauri commands for the canvas UI,
//! and the node execution engine.
//!
//! Projects live under `<app_data_dir>/open_studio/projects/<id>.json`
//! with assets and outputs in `<id>.files/{assets,output}/`. Workflow
//! JSON originates from AI output and is treated as untrusted input:
//! node kinds are whitelisted, sizes are capped, edges must be acyclic,
//! external files are copied into the project directory before use, and
//! exports never leave the project output directory. No shell execution,
//! no network access of its own (generation goes through the existing
//! Muse account protocol), no telemetry.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine as _;
use serde::{Deserialize, Serialize};

use crate::protocol_client::DirectUploadAttachment;
use crate::protocol_muse::{MuseStudioOutcome, MuseStudioSendParams};
use crate::providers::ProviderId;
use crate::session_manager::SessionManager;
use crate::storage::{AccountKey, AuthState};

pub const NODE_KINDS: &[&str] = &[
  "text",
  "asset",
  "ai_write",
  "ai_image",
  "pick_image",
  "ai_video",
  "export",
];

const MAX_NODES: usize = 100;
const MAX_EDGES: usize = 300;
const MAX_PROMPT_CHARS: usize = 20_000;
const MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_ATTACHMENT_TOTAL: usize = 64 * 1024 * 1024;

fn default_status() -> String {
  "idle".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StudioNode {
  #[serde(default)]
  pub key: String,
  #[serde(default = "default_kind")]
  pub kind: String,
  #[serde(default)]
  pub title: String,
  #[serde(default)]
  pub prompt: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub image_path: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub duration_secs: Option<f64>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub aspect_ratio: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub candidate_count: Option<u32>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub provider_id: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub account_uuid: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub pool_id: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub x: Option<f64>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub y: Option<f64>,
  #[serde(default = "default_status")]
  pub status: String,
  #[serde(default)]
  pub output_text: String,
  #[serde(default)]
  pub output_files: Vec<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub error: Option<String>,
  #[serde(default)]
  pub updated_at_ms: u64,
}

fn default_kind() -> String {
  "text".to_string()
}

impl Default for StudioNode {
  fn default() -> Self {
    Self {
      key: String::new(),
      kind: default_kind(),
      title: String::new(),
      prompt: String::new(),
      image_path: None,
      duration_secs: None,
      aspect_ratio: None,
      candidate_count: None,
      provider_id: None,
      account_uuid: None,
      pool_id: None,
      x: None,
      y: None,
      status: default_status(),
      output_text: String::new(),
      output_files: Vec::new(),
      error: None,
      updated_at_ms: 0,
    }
  }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StudioEdge {
  pub from: String,
  pub to: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub from_port: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub to_port: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StudioProject {
  #[serde(default)]
  pub id: String,
  #[serde(default)]
  pub name: String,
  #[serde(default)]
  pub nodes: Vec<StudioNode>,
  #[serde(default)]
  pub edges: Vec<StudioEdge>,
  #[serde(default)]
  pub created_at_ms: u64,
  #[serde(default)]
  pub updated_at_ms: u64,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub run_id: Option<String>,
  #[serde(default = "default_status")]
  pub run_status: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub last_error: Option<String>,
}

impl Default for StudioProject {
  fn default() -> Self {
    Self {
      id: String::new(),
      name: String::new(),
      nodes: Vec::new(),
      edges: Vec::new(),
      created_at_ms: 0,
      updated_at_ms: 0,
      run_id: None,
      run_status: default_status(),
      last_error: None,
    }
  }
}

#[derive(Debug, Clone, Serialize)]
pub struct StudioProjectSummary {
  pub id: String,
  pub name: String,
  pub node_count: usize,
  pub run_status: String,
  pub created_at_ms: u64,
  pub updated_at_ms: u64,
}

pub fn now_ms() -> u64 {
  std::time::SystemTime::now()
    .duration_since(std::time::UNIX_EPOCH)
    .map(|d| d.as_millis() as u64)
    .unwrap_or(0)
}

fn new_id() -> String {
  uuid::Uuid::new_v4().to_string()
}

fn is_safe_id(id: &str) -> bool {
  !id.is_empty()
    && id.len() <= 80
    && id
      .bytes()
      .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

async fn projects_dir(mgr: &SessionManager) -> PathBuf {
  mgr
    .app_data_dir()
    .await
    .join("open_studio")
    .join("projects")
}

fn project_json_path(dir: &Path, id: &str) -> PathBuf {
  dir.join(format!("{id}.json"))
}

fn project_files_dir(dir: &Path, id: &str) -> PathBuf {
  dir.join(format!("{id}.files"))
}

fn load_project(dir: &Path, id: &str) -> Result<StudioProject, String> {
  if !is_safe_id(id) {
    return Err("项目 id 不合法".to_string());
  }
  let path = project_json_path(dir, id);
  let raw = std::fs::read_to_string(&path)
    .map_err(|_| format!("工作台项目不存在：{id}"))?;
  serde_json::from_str(&raw).map_err(|e| format!("项目文件损坏：{e}"))
}

fn save_project(dir: &Path, project: &StudioProject) -> Result<(), String> {
  if !is_safe_id(&project.id) {
    return Err("项目 id 不合法".to_string());
  }
  std::fs::create_dir_all(dir).map_err(|e| format!("创建项目目录失败：{e}"))?;
  let files = project_files_dir(dir, &project.id);
  std::fs::create_dir_all(files.join("assets"))
    .map_err(|e| format!("创建素材目录失败：{e}"))?;
  std::fs::create_dir_all(files.join("output"))
    .map_err(|e| format!("创建输出目录失败：{e}"))?;
  let raw = serde_json::to_string_pretty(project)
    .map_err(|e| format!("序列化项目失败：{e}"))?;
  let path = project_json_path(dir, &project.id);
  let tmp = dir.join(format!(".{}.json.tmp", project.id));
  std::fs::write(&tmp, raw).map_err(|e| format!("写入项目失败：{e}"))?;
  std::fs::rename(&tmp, &path).map_err(|e| format!("保存项目失败：{e}"))?;
  Ok(())
}

fn list_projects(dir: &Path) -> Vec<StudioProjectSummary> {
  let mut out = Vec::new();
  let Ok(entries) = std::fs::read_dir(dir) else {
    return out;
  };
  for entry in entries.flatten() {
    let path = entry.path();
    if path.extension().and_then(|s| s.to_str()) != Some("json") {
      continue;
    }
    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
      continue;
    };
    if let Ok(project) = load_project(dir, stem) {
      out.push(StudioProjectSummary {
        id: project.id,
        name: project.name,
        node_count: project.nodes.len(),
        run_status: project.run_status,
        created_at_ms: project.created_at_ms,
        updated_at_ms: project.updated_at_ms,
      });
    }
  }
  out.sort_by(|a, b| b.updated_at_ms.cmp(&a.updated_at_ms));
  out
}

/// Validate and normalize a project in place. Returns warnings for
/// non-fatal fixes (e.g. dropped external image paths are handled by
/// the caller before this runs).
pub fn normalize_project(project: &mut StudioProject) -> Result<(), String> {
  project.name = project.name.trim().chars().take(120).collect();
  if project.name.is_empty() {
    project.name = "未命名工作流".to_string();
  }
  if project.nodes.is_empty() {
    return Err("工作流至少需要一个节点".to_string());
  }
  if project.nodes.len() > MAX_NODES {
    return Err(format!("节点数超过上限 {MAX_NODES}"));
  }
  if project.edges.len() > MAX_EDGES {
    return Err(format!("连线数超过上限 {MAX_EDGES}"));
  }
  let mut seen: HashSet<String> = HashSet::new();
  for (idx, node) in project.nodes.iter_mut().enumerate() {
    node.key = node.key.trim().to_string();
    if node.key.is_empty() || !is_safe_id(&node.key) {
      node.key = format!("n{}", idx + 1);
    }
    if !seen.insert(node.key.clone()) {
      let mut suffix = 2;
      loop {
        let candidate = format!("{}-{}", node.key, suffix);
        if seen.insert(candidate.clone()) {
          node.key = candidate;
          break;
        }
        suffix += 1;
      }
    }
    let kind = node.kind.trim().to_ascii_lowercase();
    node.kind = match kind.as_str() {
      "llm" | "ai-write" | "write" => "ai_write".to_string(),
      "image" => "ai_image".to_string(),
      "video" => "ai_video".to_string(),
      other => other.to_string(),
    };
    if !NODE_KINDS.contains(&node.kind.as_str()) {
      return Err(format!("不支持的节点类型：{}", node.kind));
    }
    node.title = node.title.trim().chars().take(200).collect();
    if node.prompt.chars().count() > MAX_PROMPT_CHARS {
      node.prompt = node.prompt.chars().take(MAX_PROMPT_CHARS).collect();
    }
    if let Some(d) = node.duration_secs {
      node.duration_secs = Some(d.clamp(1.0, 600.0));
    }
    if let Some(c) = node.candidate_count {
      node.candidate_count = Some(c.clamp(1, 8));
    }
    if let Some(ar) = node.aspect_ratio.take() {
      let ar = ar.trim().to_string();
      let valid = matches!(
        ar.as_str(),
        "16:9" | "9:16" | "1:1" | "4:3" | "3:4" | "3:2" | "2:3" | "21:9"
      );
      node.aspect_ratio = if valid { Some(ar) } else { None };
    }
    if !matches!(node.status.as_str(), "idle" | "running" | "done" | "error") {
      node.status = "idle".to_string();
    }
    node.output_files.retain(|f| is_safe_rel_path(f));
    if let Some(p) = node.image_path.take() {
      let p = p.trim().to_string();
      if !p.is_empty() {
        node.image_path = Some(p);
      }
    }
  }
  let keys: HashSet<&str> = project.nodes.iter().map(|n| n.key.as_str()).collect();
  project.edges.retain(|e| {
    e.from != e.to && keys.contains(e.from.as_str()) && keys.contains(e.to.as_str())
  });
  // Cycle check (Kahn).
  let order = topo_order(project, None)?;
  if order.len() != project.nodes.len() {
    return Err("工作流存在环路，无法执行".to_string());
  }
  Ok(())
}

fn is_safe_rel_path(rel: &str) -> bool {
  !rel.is_empty()
    && !rel.starts_with('/')
    && !rel.contains('\\')
    && !rel.split('/').any(|seg| seg == ".." || seg.is_empty())
}

/// Topological order of node keys, optionally restricted to a subset.
fn topo_order(
  project: &StudioProject,
  subset: Option<&HashSet<String>>,
) -> Result<Vec<String>, String> {
  let included = |key: &str| subset.map(|s| s.contains(key)).unwrap_or(true);
  let mut indegree: HashMap<String, usize> = HashMap::new();
  let mut children: HashMap<String, Vec<String>> = HashMap::new();
  for node in &project.nodes {
    if included(&node.key) {
      indegree.entry(node.key.clone()).or_insert(0);
    }
  }
  for edge in &project.edges {
    if included(&edge.from) && included(&edge.to) {
      *indegree.entry(edge.to.clone()).or_insert(0) += 1;
      children
        .entry(edge.from.clone())
        .or_default()
        .push(edge.to.clone());
    }
  }
  // Stable order: follow node declaration order among ready nodes.
  let mut order: Vec<String> = Vec::new();
  let mut done: HashSet<String> = HashSet::new();
  loop {
    let mut progressed = false;
    for node in &project.nodes {
      if !included(&node.key) || done.contains(&node.key) {
        continue;
      }
      if indegree.get(&node.key).copied().unwrap_or(0) == 0 {
        done.insert(node.key.clone());
        order.push(node.key.clone());
        if let Some(kids) = children.get(&node.key) {
          for kid in kids {
            if let Some(d) = indegree.get_mut(kid) {
              *d = d.saturating_sub(1);
            }
          }
        }
        progressed = true;
      }
    }
    if !progressed {
      break;
    }
  }
  Ok(order)
}

fn sanitize_file_name(name: &str) -> String {
  let base = Path::new(name)
    .file_name()
    .and_then(|s| s.to_str())
    .unwrap_or("file");
  let cleaned: String = base
    .chars()
    .map(|c| {
      if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
        c
      } else {
        '_'
      }
    })
    .collect();
  let cleaned = cleaned.trim_matches('.').to_string();
  if cleaned.is_empty() {
    "file".to_string()
  } else {
    cleaned.chars().take(120).collect()
  }
}

fn mime_for_ext(ext: &str) -> &'static str {
  match ext.to_ascii_lowercase().as_str() {
    "png" => "image/png",
    "jpg" | "jpeg" => "image/jpeg",
    "webp" => "image/webp",
    "gif" => "image/gif",
    "bmp" => "image/bmp",
    "mp4" => "video/mp4",
    "mov" => "video/quicktime",
    "webm" => "video/webm",
    "mp3" => "audio/mpeg",
    "wav" => "audio/wav",
    "md" | "txt" => "text/plain",
    _ => "application/octet-stream",
  }
}

fn is_media_ext(ext: &str) -> bool {
  matches!(
    ext.to_ascii_lowercase().as_str(),
    "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "mp4" | "mov" | "webm"
  )
}

fn is_image_ext(ext: &str) -> bool {
  matches!(
    ext.to_ascii_lowercase().as_str(),
    "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp"
  )
}

/// Copy an external media file into the project assets directory.
/// Returns the project-relative path (`assets/<name>`).
fn import_external_file(files_dir: &Path, raw_path: &str) -> Result<String, String> {
  let path = Path::new(raw_path.trim());
  let ext = path
    .extension()
    .and_then(|s| s.to_str())
    .unwrap_or("")
    .to_ascii_lowercase();
  if !is_media_ext(&ext) {
    return Err(format!("不支持的素材类型：{raw_path}"));
  }
  let canonical = path
    .canonicalize()
    .map_err(|_| format!("素材文件不存在：{raw_path}"))?;
  let lowered = canonical.to_string_lossy().to_ascii_lowercase();
  if lowered.contains("/.ssh/")
    || lowered.contains("/.aws/")
    || lowered.contains("/.gnupg/")
    || lowered.contains("\\.ssh\\")
    || lowered.contains("\\.aws\\")
  {
    return Err("拒绝导入敏感目录中的文件".to_string());
  }
  let meta = std::fs::metadata(&canonical).map_err(|e| format!("读取素材失败：{e}"))?;
  if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
    return Err("素材文件过大或不是普通文件".to_string());
  }
  let name = format!(
    "{}-{}",
    &new_id()[..8],
    sanitize_file_name(&canonical.to_string_lossy())
  );
  let dest_dir = files_dir.join("assets");
  std::fs::create_dir_all(&dest_dir).map_err(|e| format!("创建素材目录失败：{e}"))?;
  std::fs::copy(&canonical, dest_dir.join(&name))
    .map_err(|e| format!("复制素材失败：{e}"))?;
  Ok(format!("assets/{name}"))
}

/// For nodes whose image_path points outside the project, copy the file
/// in and rewrite the path. Failures clear the path and add a warning.
fn import_external_node_assets(
  dir: &Path,
  project: &mut StudioProject,
) -> Vec<String> {
  let files_dir = project_files_dir(dir, &project.id);
  let mut warnings = Vec::new();
  for node in project.nodes.iter_mut() {
    let Some(p) = node.image_path.clone() else {
      continue;
    };
    if is_safe_rel_path(&p) && (p.starts_with("assets/") || p.starts_with("output/")) {
      continue;
    }
    match import_external_file(&files_dir, &p) {
      Ok(rel) => node.image_path = Some(rel),
      Err(e) => {
        node.image_path = None;
        warnings.push(format!("节点「{}」素材未导入：{}", node.key, e));
      }
    }
  }
  warnings
}

fn project_to_value(project: &StudioProject) -> serde_json::Value {
  serde_json::to_value(project).unwrap_or_else(|_| serde_json::json!({}))
}

// ---------------------------------------------------------------------
// Run engine
// ---------------------------------------------------------------------

fn running_set() -> &'static std::sync::Mutex<HashSet<String>> {
static RUNNING: std::sync::OnceLock<std::sync::Mutex<HashSet<String>>> =
std::sync::OnceLock::new();
RUNNING.get_or_init(|| std::sync::Mutex::new(HashSet::new()))
}

fn is_running(project_id: &str) -> bool {
running_set()
.lock()
.map(|s| s.contains(project_id))
.unwrap_or(false)
}

/// Start a run in the background. Returns the run id.
pub fn spawn_run(
app: tauri::AppHandle,
mgr: Arc<SessionManager>,
project_id: String,
scope: String,
target_node_id: Option<String>,
) -> Result<String, String> {
if!is_safe_id(&project_id) {
return Err("项目 id 不合法".to_string());
}
{
let mut set = running_set()
.lock()
.map_err(|_| "运行状态锁异常".to_string())?;
if set.contains(&project_id) {
return Err("该项目正在运行中，请等本轮完成".to_string());
}
set.insert(project_id.clone());
}
let run_id = new_id();
let run_id_clone = run_id.clone();
tauri::async_runtime::spawn(async move {
let result = run_project(
&app,
&mgr,
&project_id,
&run_id_clone,
&scope,
target_node_id.as_deref(),
)
.await;
if let Err(e) = result {
let dir = projects_dir(&mgr).await;
if let Ok(mut project) = load_project(&dir, &project_id) {
project.run_status = "error".to_string();
project.last_error = Some(e);
project.updated_at_ms = now_ms();
let _ = save_project(&dir, &project);
}
}
if let Ok(mut set) = running_set().lock() {
set.remove(&project_id);
}
});
Ok(run_id)
}

fn downstream_set(project: &StudioProject, target: &str) -> HashSet<String> {
let mut set: HashSet<String> = HashSet::new();
let mut stack = vec![target.to_string()];
while let Some(key) = stack.pop() {
if set.insert(key.clone()) {
for edge in &project.edges {
if edge.from == key {
stack.push(edge.to.clone());
}
}
}
}
set
}

async fn run_project(
app: &tauri::AppHandle,
mgr: &Arc<SessionManager>,
project_id: &str,
run_id: &str,
scope: &str,
target_node_id: Option<&str>,
) -> Result<(), String> {
let dir = projects_dir(mgr).await;
let mut project = load_project(&dir, project_id)?;
normalize_project(&mut project)?;
let subset: Option<HashSet<String>> = match scope {
"single_node" => {
let target = target_node_id.ok_or("single_node 需要 target_node_id")?;
Some([target.to_string()].into_iter().collect())
}
"downstream" => {
let target = target_node_id.ok_or("downstream 需要 target_node_id")?;
Some(downstream_set(&project, target))
}
_ => None,
};
let order = topo_order(&project, subset.as_ref())?;
if order.is_empty() {
return Err("没有可运行的节点".to_string());
}
project.run_id = Some(run_id.to_string());
project.run_status = "running".to_string();
project.last_error = None;
project.updated_at_ms = now_ms();
save_project(&dir, &project)?;

for key in &order {
// Mark running and persist so the UI can poll progress.
if let Some(node) = project.nodes.iter_mut().find(|n| &n.key == key) {
node.status = "running".to_string();
node.error = None;
node.updated_at_ms = now_ms();
}
project.updated_at_ms = now_ms();
save_project(&dir, &project)?;

let outcome = execute_node(app, mgr, &dir, &project, key).await;
match outcome {
Ok((output_text, output_files)) => {
if let Some(node) = project.nodes.iter_mut().find(|n| &n.key == key) {
node.status = "done".to_string();
node.output_text = output_text;
node.output_files = output_files;
node.error = None;
node.updated_at_ms = now_ms();
}
project.updated_at_ms = now_ms();
save_project(&dir, &project)?;
}
Err(e) => {
if let Some(node) = project.nodes.iter_mut().find(|n| &n.key == key) {
node.status = "error".to_string();
node.error = Some(e.clone());
node.updated_at_ms = now_ms();
}
project.run_status = "error".to_string();
project.last_error = Some(format!("节点 {key} 失败：{e}"));
project.updated_at_ms = now_ms();
save_project(&dir, &project)?;
return Ok(());
}
}
}
project.run_status = "done".to_string();
project.updated_at_ms = now_ms();
save_project(&dir, &project)?;
Ok(())
}

fn upstream_nodes<'a>(project: &'a StudioProject, key: &str) -> Vec<&'a StudioNode> {
let mut out = Vec::new();
for edge in &project.edges {
if edge.to == key {
if let Some(node) = project.nodes.iter().find(|n| n.key == edge.from) {
out.push(node);
}
}
}
out
}

fn upstream_text(project: &StudioProject, key: &str) -> String {
let mut parts: Vec<String> = Vec::new();
for node in upstream_nodes(project, key) {
let text = node.output_text.trim();
if!text.is_empty() {
let label = if node.title.is_empty() {
node.key.as_str()
} else {
node.title.as_str()
};
parts.push(format!("[{label}]\n{text}"));
}
}
parts.join("\n\n")
}

fn upstream_files(project: &StudioProject, key: &str) -> Vec<String> {
let mut out: Vec<String> = Vec::new();
for node in upstream_nodes(project, key) {
for f in &node.output_files {
if!out.contains(f) {
out.push(f.clone());
}
}
}
out
}

fn read_project_file(files_dir: &Path, rel: &str) -> Result<Vec<u8>, String> {
if!is_safe_rel_path(rel) {
return Err(format!("不合法的文件路径：{rel}"));
}
let path = files_dir.join(rel);
let meta = std::fs::metadata(&path).map_err(|_| format!("文件不存在：{rel}"))?;
if!meta.is_file() || meta.len() > MAX_FILE_BYTES {
return Err(format!("文件过大或不是普通文件：{rel}"));
}
std::fs::read(&path).map_err(|e| format!("读取文件失败：{e}"))
}

fn write_output_file(
files_dir: &Path,
name: &str,
bytes: &[u8],
) -> Result<String, String> {
let out_dir = files_dir.join("output");
std::fs::create_dir_all(&out_dir).map_err(|e| format!("创建输出目录失败：{e}"))?;
let safe = sanitize_file_name(name);
let mut candidate = safe.clone();
let mut suffix = 2;
while out_dir.join(&candidate).exists() {
let stem = Path::new(&safe)
.file_stem()
.and_then(|s| s.to_str())
.unwrap_or("file");
let ext = Path::new(&safe)
.extension()
.and_then(|s| s.to_str())
.unwrap_or("");
candidate = if ext.is_empty() {
format!("{stem}-{suffix}")
} else {
format!("{stem}-{suffix}.{ext}")
};
suffix += 1;
}
std::fs::write(out_dir.join(&candidate), bytes)
.map_err(|e| format!("写入产物失败：{e}"))?;
Ok(format!("output/{candidate}"))
}

async fn execute_node(
app: &tauri::AppHandle,
mgr: &Arc<SessionManager>,
dir: &Path,
project: &StudioProject,
key: &str,
) -> Result<(String, Vec<String>), String> {
let node = project
.nodes
.iter()
.find(|n| n.key == key)
.ok_or_else(|| format!("节点不存在：{key}"))?
.clone();
let files_dir = project_files_dir(dir, &project.id);
let up_text = upstream_text(project, key);
let up_files = upstream_files(project, key);

match node.kind.as_str() {
"text" => {
let text = if node.prompt.trim().is_empty() {
up_text
} else if up_text.is_empty() {
node.prompt.clone()
} else {
format!("{}\n\n{}", up_text, node.prompt)
};
Ok((text, Vec::new()))
}
"asset" => {
let rel = node
.image_path
.clone()
.ok_or("素材节点还没有导入文件，请在画布里给它选一张参考图/视频")?;
// Verify it exists inside the project.
let _ = read_project_file(&files_dir, &rel)?;
Ok((node.prompt.clone(), vec![rel]))
}
"pick_image" => {
let picked = up_files
.iter()
.find(|f| {
Path::new(f)
.extension()
.and_then(|s| s.to_str())
.map(is_image_ext)
.unwrap_or(false)
})
.cloned()
.ok_or("上游没有可挑选的图片产物")?;
Ok((up_text, vec![picked]))
}
"export" => {
let mut exported: Vec<String> = Vec::new();
for rel in &up_files {
if rel.starts_with("output/") {
if!exported.contains(rel) {
exported.push(rel.clone());
}
continue;
}
let bytes = read_project_file(&files_dir, rel)?;
let name = Path::new(rel)
.file_name()
.and_then(|s| s.to_str())
.unwrap_or("file");
exported.push(write_output_file(&files_dir, name, &bytes)?);
}
let summary = if node.prompt.trim().is_empty() {
up_text.clone()
} else if up_text.is_empty() {
node.prompt.clone()
} else {
format!("{}\n\n{}", node.prompt, up_text)
};
if!summary.trim().is_empty() {
let name = format!("{}-summary.md", sanitize_file_name(&node.key));
let rel = write_output_file(&files_dir, &name, summary.as_bytes())?;
exported.push(rel);
}
if exported.is_empty() {
return Err("上游没有任何产物可导出".to_string());
}
Ok((summary, exported))
}
"ai_write" | "ai_image" | "ai_video" => {
execute_ai_node(app, mgr, &files_dir, project, &node, &up_text, &up_files).await
}
other => Err(format!("不支持的节点类型：{other}")),
}
}

async fn execute_ai_node(
app: &tauri::AppHandle,
mgr: &Arc<SessionManager>,
files_dir: &Path,
project: &StudioProject,
node: &StudioNode,
up_text: &str,
up_files: &[String],
) -> Result<(String, Vec<String>), String> {
if let Some(provider) = node.provider_id.as_deref() {
let provider = provider.trim();
if!provider.is_empty() && provider!= "muse" {
return Err(format!(
"开源工作台暂只支持 Muse 账号生成，节点指定了 {provider}"
));
}
}
// Pick the account: node-specified first, else first usable Muse one.
let snapshot = mgr.get_snapshot().await;
let muse_accounts: Vec<_> = snapshot
.accounts
.iter()
.filter(|a| a.provider_id.is_muse())
.collect();
if muse_accounts.is_empty() {
return Err("没有已登录的 Muse 账号，无法生成".to_string());
}
let account = match node.account_uuid.as_deref().map(str::trim) {
Some(uuid) if!uuid.is_empty() => muse_accounts
.iter()
.find(|a| a.uuid == uuid)
.copied()
.ok_or_else(|| format!("节点指定的 Muse 账号不存在：{uuid}"))?,
_ => muse_accounts
.iter()
.find(|a| a.auth_state == AuthState::Authenticated)
.or_else(|| {
muse_accounts
.iter()
.find(|a| a.auth_state!= AuthState::LoggedOut)
})
.copied()
.ok_or("Muse 账号都已登出，请重新登录后再运行")?,
};
let account_key = AccountKey {
provider_id: ProviderId::muse(),
uuid: account.uuid.clone(),
};
let cookie_header = mgr
.read_protocol_cookie_header_for_key(app, &account_key)
.await?;
if cookie_header.trim().is_empty() {
return Err(format!("账号「{}」缺少登录 Cookie，请重新登录", account.alias));
}
#[cfg(desktop)]
let proxy_url = mgr
.resolve_external_proxy_url(
&account.uuid,
"muse",
Some(account.alias.as_str()),
account.proxy_pool_id.as_deref(),
account.proxy_url.as_deref(),
)
.await
.unwrap_or(None);
#[cfg(not(desktop))]
let proxy_url = account
.proxy_url
.as_deref()
.and_then(|raw| url::Url::parse(raw).ok());

// Attachments: node's own asset first, then upstream media files.
let mut attachment_rels: Vec<String> = Vec::new();
if let Some(rel) = node.image_path.clone() {
attachment_rels.push(rel);
}
for rel in up_files {
if!attachment_rels.contains(rel) {
attachment_rels.push(rel.clone());
}
}
let mut attachments: Vec<DirectUploadAttachment> = Vec::new();
let mut total: usize = 0;
for rel in attachment_rels.iter().take(6) {
let ext = Path::new(rel)
.extension()
.and_then(|s| s.to_str())
.unwrap_or("");
if!is_media_ext(ext) {
continue;
}
let bytes = read_project_file(files_dir, rel)?;
total += bytes.len();
if total > MAX_ATTACHMENT_TOTAL {
return Err("参考素材总大小超过 64MB 上限".to_string());
}
let name = Path::new(rel)
.file_name()
.and_then(|s| s.to_str())
.unwrap_or("asset")
.to_string();
attachments.push(DirectUploadAttachment {
name,
mime_type: mime_for_ext(ext).to_string(),
data_base64: base64::engine::general_purpose::STANDARD.encode(&bytes),
size: bytes.len(),
local_path: None,
extracted_text: None,
});
}

let aspect = node.aspect_ratio.as_deref().unwrap_or("16:9");
let mut prompt = String::new();
match node.kind.as_str() {
"ai_image" => {
let count = node.candidate_count.unwrap_or(1);
prompt.push_str(&format!(
"请直接生成图片（使用你的图片生成能力，不要只用文字描述画面）。画幅 {aspect}，生成 {count} 张。\n\n"
));
}
"ai_video" => {
let duration = node.duration_secs.unwrap_or(10.0);
prompt.push_str(&format!(
"请直接生成视频（使用你的视频生成能力，不要只用文字描述画面）。画幅 {aspect}，时长约 {duration:.0} 秒。\n\n"
));
}
_ => {}
}
if!node.prompt.trim().is_empty() {
prompt.push_str(node.prompt.trim());
prompt.push_str("\n\n");
}
if!up_text.trim().is_empty() {
prompt.push_str("以下是上游节点的内容，请在此基础上完成：\n\n");
prompt.push_str(up_text.trim());
}
if prompt.trim().is_empty() {
return Err("AI 节点没有提示词，也没有上游内容".to_string());
}

let (timeout, expected_kind) = match node.kind.as_str() {
"ai_video" => (900u64, Some("video".to_string())),
"ai_image" => (600u64, Some("image".to_string())),
_ => (300u64, None),
};
let params = MuseStudioSendParams {
account_uuid: account.uuid.clone(),
proxy_url,
cookie_header,
session_id: None,
session_title: format!("创意工作台 · {} · {}", project.name, node.key),
request_node_id: new_id(),
prompt,
attachments,
hard_timeout_secs: timeout,
allow_thumbnail_fallback: false,
max_media_bytes: 64 * 1024 * 1024,
auto_approve: true,
expected_media_kind: expected_kind,
};
let outcome =
crate::protocol_muse::send_studio_muse_request(params, None, |_sid, _node| async {
Ok(())
})
.await;
match outcome {
MuseStudioOutcome::Completed { text, media,..} => {
let mut files: Vec<String> = Vec::new();
let mut notes: Vec<String> = Vec::new();
for (idx, item) in media.iter().enumerate() {
match &item.bytes {
Some(bytes) if!bytes.is_empty() => {
let ext = item
.name
.as_deref()
.and_then(|n| Path::new(n).extension().and_then(|s| s.to_str()))
.map(|s| s.to_ascii_lowercase())
.filter(|e| is_media_ext(e))
.unwrap_or_else(|| {
match item.mime_type.as_deref().unwrap_or("") {
"image/png" => "png".to_string(),
"image/webp" => "webp".to_string(),
"video/mp4" => "mp4".to_string(),
"video/webm" => "webm".to_string(),
_ if item.kind == "video" => "mp4".to_string(),
_ => "jpg".to_string(),
}
});
let name = format!("{}-{}.{}", sanitize_file_name(&node.key), idx + 1, ext);
files.push(write_output_file(files_dir, &name, bytes)?);
}
_ => {
if let Some(err) = &item.download_error {
notes.push(format!("产物下载失败：{err}"));
} else if let Some(url) = &item.remote_url {
notes.push(format!("产物远程地址：{url}"));
}
}
}
}
let mut output_text = text;
if!notes.is_empty() {
if!output_text.trim().is_empty() {
output_text.push_str("\n\n");
}
output_text.push_str(&notes.join("\n"));
}
if node.kind == "ai_write" {
if output_text.trim().is_empty() {
return Err("AI 写作节点没有返回文本".to_string());
}
let name = format!("{}.md", sanitize_file_name(&node.key));
files.push(write_output_file(files_dir, &name, output_text.as_bytes())?);
} else if files.is_empty() {
let excerpt: String = output_text.chars().take(300).collect();
return Err(format!(
"生成完成但没有拿到{}产物。模型回复：{excerpt}",
if node.kind == "ai_video" { "视频"} else { "图片"}
));
}
Ok((output_text, files))
}
MuseStudioOutcome::NeedsApproval {..} => {
Err("生成需要人工审批，已中止；请在该账号会话里处理审批后重跑".to_string())
}
MuseStudioOutcome::NeedsVerify { reason,..} => {
Err(format!("提交状态不确定，为避免重复消耗额度已中止：{reason}"))
}
MuseStudioOutcome::NeedsAuth(msg) => Err(format!("账号需要重新登录：{msg}")),
MuseStudioOutcome::FailedBeforeSubmit(msg) => Err(msg),
}
}

// ---------------------------------------------------------------------
// MCP tool surface + Tauri commands
// ---------------------------------------------------------------------

pub fn is_manual_approval(_approval_id: &str, _session_id: Option<&str>) -> bool {
  false
}

fn project_from_spec(spec: &serde_json::Value) -> Result<StudioProject, String> {
  let obj = spec
    .as_object()
    .ok_or("工作流规格必须是 JSON 对象")?;
  let mut project = StudioProject {
    id: new_id(),
    name: obj
      .get("name")
      .and_then(|v| v.as_str())
      .unwrap_or("未命名工作流")
      .to_string(),
    created_at_ms: now_ms(),
    updated_at_ms: now_ms(),
    ..Default::default()
  };
  let nodes_val = obj
    .get("nodes")
    .cloned()
    .ok_or("工作流规格缺少 nodes")?;
  project.nodes = serde_json::from_value(nodes_val)
    .map_err(|e| format!("nodes 格式不合法：{e}"))?;
  if let Some(edges_val) = obj.get("edges") {
    project.edges = serde_json::from_value(edges_val.clone())
      .map_err(|e| format!("edges 格式不合法：{e}"))?;
  }
  Ok(project)
}

pub mod commands {
  use super::*;
  use tauri::State;

  pub async fn execute_studio_tool(
    app: &tauri::AppHandle,
    mgr: &Arc<SessionManager>,
    tool_name: &str,
    args: &serde_json::Value,
  ) -> Result<serde_json::Value, String> {
    let dir = projects_dir(mgr).await;
    match tool_name {
      "diehao_studio_list_projects" => Ok(serde_json::json!({
        "ok": true,
        "engine": "open-studio",
        "projects": list_projects(&dir),
        "capabilities": {
          "node_kinds": NODE_KINDS,
          "scopes": ["full_canvas", "single_node", "downstream"],
        },
      })),
      "diehao_studio_create_workflow" => {
        let mut project = project_from_spec(args)?;
        normalize_project(&mut project)?;
        let warnings = import_external_node_assets(&dir, &mut project);
        project.updated_at_ms = now_ms();
        save_project(&dir, &project)?;
        let auto_run = args
          .get("auto_run")
          .and_then(|v| v.as_bool())
          .unwrap_or(false);
        let run_id = if auto_run {
          Some(spawn_run(
            app.clone(),
            Arc::clone(mgr),
            project.id.clone(),
            "full_canvas".to_string(),
            None,
          )?)
        } else {
          None
        };
        Ok(serde_json::json!({
          "ok": true,
          "name": project.name,
          "project_id": project.id,
          "run_id": run_id,
          "warnings": warnings,
        }))
      }
      "diehao_studio_run_workflow" => {
        let project_id = args
          .get("project_id")
          .and_then(|v| v.as_str())
          .ok_or("缺少 project_id")?
          .to_string();
        // Ensure the project exists before spawning.
        let _ = load_project(&dir, &project_id)?;
        let scope = args
          .get("scope")
          .and_then(|v| v.as_str())
          .unwrap_or("full_canvas")
          .to_string();
        let target = args
          .get("target_node_id")
          .and_then(|v| v.as_str())
          .map(|s| s.to_string());
        let run_id = spawn_run(app.clone(), Arc::clone(mgr), project_id.clone(), scope, target)?;
        Ok(serde_json::json!({
          "ok": true,
          "project_id": project_id,
          "run_id": run_id,
        }))
      }
      "diehao_studio_get_status" => {
        let project_id = args
          .get("project_id")
          .and_then(|v| v.as_str())
          .ok_or("缺少 project_id")?;
        let project = load_project(&dir, project_id)?;
        let mut value = project_to_value(&project);
        if let Some(obj) = value.as_object_mut() {
          obj.insert("ok".to_string(), serde_json::json!(true));
          obj.insert(
            "project_id".to_string(),
            serde_json::json!(project.id),
          );
          obj.insert(
            "running".to_string(),
            serde_json::json!(is_running(&project.id)),
          );
        }
        Ok(value)
      }
      other => Err(format!("未知的工作台工具：{other}")),
    }
  }

  #[tauri::command]
  pub async fn studio_list_projects(
    mgr: State<'_, Arc<SessionManager>>,
  ) -> Result<Vec<StudioProjectSummary>, String> {
    let dir = projects_dir(mgr.inner()).await;
    Ok(list_projects(&dir))
  }

  #[tauri::command]
  pub async fn studio_get_project(
    mgr: State<'_, Arc<SessionManager>>,
    project_id: String,
  ) -> Result<StudioProject, String> {
    let dir = projects_dir(mgr.inner()).await;
    load_project(&dir, &project_id)
  }

  #[tauri::command]
  pub async fn studio_create_project(
    mgr: State<'_, Arc<SessionManager>>,
    name: Option<String>,
  ) -> Result<StudioProject, String> {
    let dir = projects_dir(mgr.inner()).await;
    let mut project = StudioProject {
      id: new_id(),
      name: name.unwrap_or_else(|| "未命名工作流".to_string()),
      created_at_ms: now_ms(),
      updated_at_ms: now_ms(),
      nodes: vec![StudioNode {
        key: "n1".to_string(),
        kind: "text".to_string(),
        title: "脚本".to_string(),
        x: Some(80.0),
        y: Some(80.0),
        ..Default::default()
      }],
      ..Default::default()
    };
    normalize_project(&mut project)?;
    save_project(&dir, &project)?;
    Ok(project)
  }

  #[tauri::command]
  pub async fn studio_save_project(
    mgr: State<'_, Arc<SessionManager>>,
    project: StudioProject,
  ) -> Result<StudioProject, String> {
    let dir = projects_dir(mgr.inner()).await;
    let mut project = project;
    if !is_safe_id(&project.id) {
      return Err("项目 id 不合法".to_string());
    }
    if is_running(&project.id) {
      return Err("项目正在运行中，运行结束后再保存".to_string());
    }
    // Preserve creation time and run state from disk.
    if let Ok(existing) = load_project(&dir, &project.id) {
      project.created_at_ms = existing.created_at_ms;
      project.run_id = existing.run_id;
      project.run_status = existing.run_status;
      project.last_error = existing.last_error;
    } else if project.created_at_ms == 0 {
      project.created_at_ms = now_ms();
    }
    normalize_project(&mut project)?;
    let _warnings = import_external_node_assets(&dir, &mut project);
    project.updated_at_ms = now_ms();
    save_project(&dir, &project)?;
    Ok(project)
  }

  #[tauri::command]
  pub async fn studio_delete_project(
    mgr: State<'_, Arc<SessionManager>>,
    project_id: String,
  ) -> Result<serde_json::Value, String> {
    if !is_safe_id(&project_id) {
      return Err("项目 id 不合法".to_string());
    }
    if is_running(&project_id) {
      return Err("项目正在运行中，不能删除".to_string());
    }
    let dir = projects_dir(mgr.inner()).await;
    let _ = std::fs::remove_file(project_json_path(&dir, &project_id));
    let _ = std::fs::remove_dir_all(project_files_dir(&dir, &project_id));
    Ok(serde_json::json!({ "ok": true }))
  }

  #[tauri::command]
  pub async fn studio_run_project(
    app: tauri::AppHandle,
    mgr: State<'_, Arc<SessionManager>>,
    project_id: String,
    scope: Option<String>,
    target_node_id: Option<String>,
  ) -> Result<serde_json::Value, String> {
    let dir = projects_dir(mgr.inner()).await;
    let _ = load_project(&dir, &project_id)?;
    let run_id = spawn_run(
      app,
      Arc::clone(mgr.inner()),
      project_id.clone(),
      scope.unwrap_or_else(|| "full_canvas".to_string()),
      target_node_id,
    )?;
    Ok(serde_json::json!({
      "ok": true,
      "project_id": project_id,
      "run_id": run_id,
    }))
  }

  #[tauri::command]
  pub async fn studio_get_status(
    mgr: State<'_, Arc<SessionManager>>,
    project_id: String,
  ) -> Result<StudioProject, String> {
    let dir = projects_dir(mgr.inner()).await;
    load_project(&dir, &project_id)
  }

  #[tauri::command]
  pub async fn studio_import_asset(
    mgr: State<'_, Arc<SessionManager>>,
    project_id: String,
    node_key: String,
    name: String,
    data_base64: String,
  ) -> Result<StudioProject, String> {
    let dir = projects_dir(mgr.inner()).await;
    let mut project = load_project(&dir, &project_id)?;
    let safe_name = sanitize_file_name(&name);
    let ext = Path::new(&safe_name)
      .extension()
      .and_then(|s| s.to_str())
      .unwrap_or("")
      .to_ascii_lowercase();
    if !is_media_ext(&ext) {
      return Err("只支持导入图片或视频素材".to_string());
    }
    if data_base64.len() > (MAX_FILE_BYTES as usize) * 2 {
      return Err("素材文件过大（上限 32MB）".to_string());
    }
    let bytes = base64::engine::general_purpose::STANDARD
      .decode(data_base64.trim())
      .map_err(|_| "素材数据解码失败".to_string())?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
      return Err("素材文件过大（上限 32MB）".to_string());
    }
    let files_dir = project_files_dir(&dir, &project.id);
    let assets_dir = files_dir.join("assets");
    std::fs::create_dir_all(&assets_dir).map_err(|e| format!("创建素材目录失败：{e}"))?;
    let stored = format!("{}-{}", &new_id()[..8], safe_name);
    std::fs::write(assets_dir.join(&stored), &bytes)
      .map_err(|e| format!("写入素材失败：{e}"))?;
    let rel = format!("assets/{stored}");
    let node = project
      .nodes
      .iter_mut()
      .find(|n| n.key == node_key)
      .ok_or_else(|| format!("节点不存在：{node_key}"))?;
    node.image_path = Some(rel);
    node.updated_at_ms = now_ms();
    project.updated_at_ms = now_ms();
    save_project(&dir, &project)?;
    Ok(project)
  }

  #[tauri::command]
  pub async fn studio_read_output_file(
    mgr: State<'_, Arc<SessionManager>>,
    project_id: String,
    path: String,
  ) -> Result<serde_json::Value, String> {
    if !is_safe_id(&project_id) {
      return Err("项目 id 不合法".to_string());
    }
    let dir = projects_dir(mgr.inner()).await;
    let files_dir = project_files_dir(&dir, &project_id);
    let bytes = read_project_file(&files_dir, &path)?;
    let name = Path::new(&path)
      .file_name()
      .and_then(|s| s.to_str())
      .unwrap_or("file")
      .to_string();
    let ext = Path::new(&path)
      .extension()
      .and_then(|s| s.to_str())
      .unwrap_or("");
    Ok(serde_json::json!({
      "name": name,
      "mime_type": mime_for_ext(ext),
      "size": bytes.len(),
      "data_base64": base64::engine::general_purpose::STANDARD.encode(&bytes),
    }))
  }
}
