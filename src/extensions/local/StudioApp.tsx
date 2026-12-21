import { useEffect, useMemo, useRef, useSyncExternalStore } from "react";
import { invoke } from "@tauri-apps/api/core";
import {
  Background,
  Controls,
  Handle,
  MiniMap,
  Position,
  ReactFlow,
  type Connection,
  type Edge,
  type OnEdgesChange,
  type Node,
  type OnNodesChange,
  type NodeProps,
} from "@xyflow/react";
import "@xyflow/react/dist/style.css";
import dagre from "@dagrejs/dagre";

// ------------------------------------------------------------------
// Types mirroring the Rust open_studio module (snake_case on the wire)
// ------------------------------------------------------------------

export interface StudioNodeData {
  key: string;
  kind: string;
  title: string;
  prompt: string;
  image_path?: string | null;
  duration_secs?: number | null;
  aspect_ratio?: string | null;
  candidate_count?: number | null;
  provider_id?: string | null;
  account_uuid?: string | null;
  pool_id?: string | null;
  x?: number | null;
  y?: number | null;
  status: string;
  output_text: string;
  output_files: string[];
  error?: string | null;
  updated_at_ms: number;
}

export interface StudioEdgeData {
  from: string;
  to: string;
  from_port?: string | null;
  to_port?: string | null;
}

export interface StudioProject {
  id: string;
  name: string;
  nodes: StudioNodeData[];
  edges: StudioEdgeData[];
  created_at_ms: number;
  updated_at_ms: number;
  run_id?: string | null;
  run_status: string;
  last_error?: string | null;
}

export interface StudioSummary {
  id: string;
  name: string;
  node_count: number;
  run_status: string;
  created_at_ms: number;
  updated_at_ms: number;
}

export interface AccountLite {
  uuid: string;
  alias: string;
  authState: string;
}

const KIND_LABELS: Record<string, string> = {
  text: "文本",
  asset: "参考素材",
  ai_write: "AI 写作",
  ai_image: "AI 出图",
  pick_image: "选图",
  ai_video: "AI 视频",
  export: "导出",
};

const KIND_COLORS: Record<string, string> = {
  text: "#8ab4f8",
  asset: "#f9ab78",
  ai_write: "#c58af9",
  ai_image: "#81c995",
  pick_image: "#fdd663",
  ai_video: "#f28b82",
  export: "#9aa0a6",
};

const STATUS_LABELS: Record<string, string> = {
  idle: "未运行",
  running: "运行中",
  done: "完成",
  error: "失败",
};

async function call<T>(name: string, args?: Record<string, unknown>): Promise<T> {
  return invoke<T>(`plugin:open-studio|${name}`, args);
}

// ------------------------------------------------------------------
// Module-level store: survives host rerenders that remount React.
// ------------------------------------------------------------------

interface Store {
  projects: StudioSummary[];
  project: StudioProject | null;
  selectedKey: string | null;
  dirty: boolean;
  busy: boolean;
  error: string;
  accounts: AccountLite[];
  toast: (msg: string) => void;
  previews: Map<string, string>;
  loadedOnce: boolean;
}

const store: Store = {
  projects: [],
  project: null,
  selectedKey: null,
  dirty: false,
  busy: false,
  error: "",
  accounts: [],
  toast: () => {},
  previews: new Map(),
  loadedOnce: false,
};

let version = 0;
const listeners = new Set<() => void>();
function emit() {
  version += 1;
  for (const fn of listeners) fn();
}
function subscribe(fn: () => void) {
  listeners.add(fn);
  return () => {
    listeners.delete(fn);
  };
}

export function setStudioAccounts(accounts: AccountLite[]) {
  const same =
    accounts.length === store.accounts.length &&
    accounts.every(
      (a, i) =>
        a.uuid === store.accounts[i]?.uuid &&
        a.alias === store.accounts[i]?.alias &&
        a.authState === store.accounts[i]?.authState
    );
  if (!same) {
    store.accounts = accounts;
    emit();
  }
}

export function setStudioToast(fn: (msg: string) => void) {
  store.toast = fn;
}

function setError(e: unknown) {
  store.error = e instanceof Error ? e.message : String(e);
  emit();
}

export async function refreshProjects(selectFirst = false) {
  try {
    store.projects = await call<StudioSummary[]>("studio_list_projects");
    store.error = "";
    if (selectFirst && !store.project && store.projects.length > 0) {
      await openProject(store.projects[0].id);
      return;
    }
    emit();
  } catch (e) {
    setError(e);
  }
}

export async function openProject(id: string) {
  try {
    store.busy = true;
    emit();
    store.project = await call<StudioProject>("studio_get_project", {
      projectId: id,
    });
    store.selectedKey = store.project.nodes[0]?.key ?? null;
    store.dirty = false;
    store.error = "";
  } catch (e) {
    setError(e);
  } finally {
    store.busy = false;
    emit();
  }
}

export async function createProject() {
  try {
    const project = await call<StudioProject>("studio_create_project", {
      name: null,
    });
    store.project = project;
    store.selectedKey = project.nodes[0]?.key ?? null;
    store.dirty = false;
    await refreshProjects();
    store.toast("已新建工作流");
  } catch (e) {
    setError(e);
  }
}

async function saveProject(): Promise<boolean> {
  if (!store.project) return false;
  try {
    store.busy = true;
    emit();
    store.project = await call<StudioProject>("studio_save_project", {
      project: store.project,
    });
    store.dirty = false;
    store.error = "";
    await refreshProjects();
    return true;
  } catch (e) {
    setError(e);
    return false;
  } finally {
    store.busy = false;
    emit();
  }
}

function mutateProject(fn: (p: StudioProject) => void) {
  if (!store.project) return;
  fn(store.project);
  store.dirty = true;
  emit();
}

function mutateNode(key: string, fn: (n: StudioNodeData) => void) {
  mutateProject((p) => {
    const node = p.nodes.find((n) => n.key === key);
    if (node) fn(node);
  });
}

// ------------------------------------------------------------------
// Canvas node rendering
// ------------------------------------------------------------------

type FlowNode = Node<{ node: StudioNodeData }, "studio">;

function StudioNodeView({ data, selected }: NodeProps<FlowNode>) {
  const node = data.node;
  const color = KIND_COLORS[node.kind] ?? "#9aa0a6";
  const statusColor =
    node.status === "done"
      ? "#81c995"
      : node.status === "running"
        ? "#fdd663"
        : node.status === "error"
          ? "#f28b82"
          : "#5f6368";
  return (
    <div
      style={{
        width: 220,
        borderRadius: 12,
        border: `1.5px solid ${selected ? "#8ab4f8" : "rgba(255,255,255,0.16)"}`,
        background: "rgba(24,28,38,0.96)",
        color: "#e8eaed",
        padding: "10px 12px",
        boxShadow: "0 6px 18px rgba(0,0,0,0.35)",
        fontSize: 12,
      }}
    >
      <Handle type="target" position={Position.Left} />
      <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
        <span
          style={{
            background: color,
            color: "#202124",
            borderRadius: 6,
            padding: "1px 6px",
            fontWeight: 600,
            fontSize: 11,
          }}
        >
          {KIND_LABELS[node.kind] ?? node.kind}
        </span>
        <span
          style={{
            marginLeft: "auto",
            color: statusColor,
            fontSize: 11,
          }}
        >
          ● {STATUS_LABELS[node.status] ?? node.status}
        </span>
      </div>
      <div
        style={{
          marginTop: 6,
          fontWeight: 600,
          fontSize: 13,
          whiteSpace: "nowrap",
          overflow: "hidden",
          textOverflow: "ellipsis",
        }}
      >
        {node.title || node.key}
      </div>
      {node.prompt ? (
        <div
          style={{
            marginTop: 4,
            color: "#9aa0a6",
            display: "-webkit-box",
            WebkitLineClamp: 2,
            WebkitBoxOrient: "vertical",
            overflow: "hidden",
          }}
        >
          {node.prompt}
        </div>
      ) : null}
      {node.output_files.length > 0 ? (
        <div style={{ marginTop: 4, color: "#81c995" }}>
          产物 {node.output_files.length} 个
        </div>
      ) : null}
      {node.error ? (
        <div style={{ marginTop: 4, color: "#f28b82" }}>{node.error}</div>
      ) : null}
      <Handle type="source" position={Position.Right} />
    </div>
  );
}

const nodeTypes = { studio: StudioNodeView };

// ------------------------------------------------------------------
// Main app
// ------------------------------------------------------------------

export function StudioApp() {
  useSyncExternalStore(subscribe, () => version);
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const project = store.project;
  const running = project?.run_status === "running";

  useEffect(() => {
    if (!store.loadedOnce) {
      store.loadedOnce = true;
      void refreshProjects(true);
    }
  }, []);

  // Poll run status while running.
  useEffect(() => {
    if (!running || !project) return;
    const timer = window.setInterval(async () => {
      try {
        const fresh = await call<StudioProject>("studio_get_status", {
          projectId: project.id,
        });
        store.project = fresh;
        if (fresh.run_status !== "running") {
          store.dirty = false;
          void refreshProjects();
          store.toast(
            fresh.run_status === "done"
              ? "工作流运行完成"
              : `工作流运行失败：${fresh.last_error ?? ""}`
          );
        }
        emit();
      } catch {
        // keep polling
      }
    }, 2000);
    return () => window.clearInterval(timer);
  }, [running, project?.id]);

  const flowNodes: FlowNode[] = useMemo(() => {
    if (!project) return [];
    return project.nodes.map((node, idx) => ({
      id: node.key,
      type: "studio" as const,
      position: {
        x: node.x ?? 80 + (idx % 4) * 280,
        y: node.y ?? 80 + Math.floor(idx / 4) * 200,
      },
      data: { node },
      selected: node.key === store.selectedKey,
    }));
  }, [project, store.selectedKey, version]);

  const flowEdges: Edge[] = useMemo(() => {
    if (!project) return [];
    return project.edges.map((e, idx) => ({
      id: `e-${e.from}-${e.to}-${idx}`,
      source: e.from,
      target: e.to,
      animated: running,
    }));
  }, [project, running]);

  const selected =
    project?.nodes.find((n) => n.key === store.selectedKey) ?? null;

  const onNodesChange: OnNodesChange<FlowNode> = (changes) => {
    for (const change of changes) {
      if (change.type === "position" && change.position) {
        const { x, y } = change.position;
        mutateNode(change.id, (n) => {
          n.x = x;
          n.y = y;
        });
      }
    }
  };

  const onEdgesChange: OnEdgesChange = (changes) => {
    for (const change of changes) {
      if (change.type === "remove") {
        mutateProject((p) => {
          p.edges = p.edges.filter(
            (e, idx) => `e-${e.from}-${e.to}-${idx}` !== change.id
          );
        });
      }
    }
  };

  const onConnect = (conn: Connection) => {
    if (!conn.source || !conn.target || conn.source === conn.target) return;
    mutateProject((p) => {
      if (!p.edges.some((e) => e.from === conn.source && e.to === conn.target)) {
        p.edges.push({ from: conn.source!, to: conn.target! });
      }
    });
  };

  const autoLayout = () => {
    if (!project) return;
    const g = new dagre.graphlib.Graph();
    g.setGraph({ rankdir: "LR", nodesep: 60, ranksep: 110 });
    g.setDefaultEdgeLabel(() => ({}));
    for (const node of project.nodes) {
      g.setNode(node.key, { width: 220, height: 120 });
    }
    for (const edge of project.edges) {
      g.setEdge(edge.from, edge.to);
    }
    dagre.layout(g);
    mutateProject((p) => {
      for (const node of p.nodes) {
        const pos = g.node(node.key);
        if (pos) {
          node.x = pos.x - 110;
          node.y = pos.y - 60;
        }
      }
    });
  };

  const addNode = (kind: string) => {
    if (!project) return;
    const base = `n${project.nodes.length + 1}`;
    let key = base;
    let suffix = 2;
    while (project.nodes.some((n) => n.key === key)) {
      key = `${base}-${suffix}`;
      suffix += 1;
    }
    mutateProject((p) => {
      p.nodes.push({
        key,
        kind,
        title: KIND_LABELS[kind] ?? kind,
        prompt: "",
        x: 120 + p.nodes.length * 36,
        y: 120 + p.nodes.length * 28,
        status: "idle",
        output_text: "",
        output_files: [],
        updated_at_ms: Date.now(),
      });
    });
    store.selectedKey = key;
    emit();
  };

  const deleteSelected = () => {
    if (!selected) return;
    const key = selected.key;
    mutateProject((p) => {
      p.nodes = p.nodes.filter((n) => n.key !== key);
      p.edges = p.edges.filter((e) => e.from !== key && e.to !== key);
    });
    store.selectedKey = null;
    emit();
  };

  const runWorkflow = async (scope: string, target?: string) => {
    if (!project) return;
    if (store.dirty) {
      const ok = await saveProject();
      if (!ok) return;
    }
    try {
      await call("studio_run_project", {
        projectId: project.id,
        scope,
        targetNodeId: target ?? null,
      });
      if (store.project) {
        store.project.run_status = "running";
        emit();
      }
      store.toast("工作流已启动运行");
    } catch (e) {
      setError(e);
    }
  };

  const deleteProject = async () => {
    if (!project) return;
    if (!window.confirm(`删除工作流「${project.name}」及其产物？`)) return;
    try {
      await call("studio_delete_project", { projectId: project.id });
      store.project = null;
      store.selectedKey = null;
      await refreshProjects(true);
    } catch (e) {
      setError(e);
    }
  };

  const importAsset = async (file: File) => {
    if (!project || !selected) return;
    if (store.dirty) {
      const ok = await saveProject();
      if (!ok) return;
    }
    const buf = await file.arrayBuffer();
    let binary = "";
    const bytes = new Uint8Array(buf);
    const chunk = 0x8000;
    for (let i = 0; i < bytes.length; i += chunk) {
      binary += String.fromCharCode(...bytes.subarray(i, i + chunk));
    }
    try {
      store.project = await call<StudioProject>("studio_import_asset", {
        projectId: project.id,
        nodeKey: selected.key,
        name: file.name,
        dataBase64: btoa(binary),
      });
      store.dirty = false;
      store.toast("素材已导入");
      emit();
    } catch (e) {
      setError(e);
    }
  };

  const loadPreview = async (rel: string) => {
    if (!project) return;
    const cacheKey = `${project.id}:${rel}`;
    if (store.previews.has(cacheKey)) return;
    try {
      const res = await call<{ mime_type: string; data_base64: string }>(
        "studio_read_output_file",
        { projectId: project.id, path: rel }
      );
      store.previews.set(
        cacheKey,
        `data:${res.mime_type};base64,${res.data_base64}`
      );
      emit();
    } catch {
      // preview is best-effort
    }
  };

  const previewFiles: string[] = [];
  if (selected) {
    if (selected.image_path) previewFiles.push(selected.image_path);
    for (const f of selected.output_files) {
      if (!previewFiles.includes(f)) previewFiles.push(f);
    }
  }
  useEffect(() => {
    for (const rel of previewFiles) {
      if (/\.(png|jpe?g|webp|gif|bmp|mp4|mov|webm)$/i.test(rel)) {
        void loadPreview(rel);
      }
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [selected?.key, previewFiles.join("|"), project?.id]);

  const btn: React.CSSProperties = {
    background: "rgba(255,255,255,0.08)",
    color: "#e8eaed",
    border: "1px solid rgba(255,255,255,0.16)",
    borderRadius: 8,
    padding: "5px 12px",
    cursor: "pointer",
    fontSize: 12,
  };
  const input: React.CSSProperties = {
    width: "100%",
    background: "rgba(255,255,255,0.06)",
    color: "#e8eaed",
    border: "1px solid rgba(255,255,255,0.14)",
    borderRadius: 8,
    padding: "6px 8px",
    fontSize: 12,
    boxSizing: "border-box",
  };
  const label: React.CSSProperties = {
    display: "block",
    color: "#9aa0a6",
    fontSize: 11,
    margin: "10px 0 4px",
  };

  return (
    <div
      style={{
        display: "flex",
        height: "100%",
        minHeight: 0,
        color: "#e8eaed",
        fontSize: 13,
      }}
    >
      {/* Project list */}
      <div
        style={{
          width: 210,
          flex: "0 0 210px",
          borderRight: "1px solid rgba(255,255,255,0.1)",
          padding: 12,
          overflowY: "auto",
        }}
      >
        <div style={{ display: "flex", alignItems: "center", marginBottom: 10 }}>
          <strong>创意工作台</strong>
          <button
            style={{ ...btn, marginLeft: "auto" }}
            onClick={() => void createProject()}
          >
            + 新建
          </button>
        </div>
        {store.projects.length === 0 ? (
          <div style={{ color: "#9aa0a6", lineHeight: 1.6 }}>
            还没有工作流。点「+ 新建」，或在群聊里让 AI 生成工作流后点「生成到工作台」。
          </div>
        ) : (
          store.projects.map((p) => (
            <div
              key={p.id}
              onClick={() => void openProject(p.id)}
              style={{
                padding: "8px 10px",
                borderRadius: 10,
                cursor: "pointer",
                marginBottom: 6,
                background:
                  project?.id === p.id
                    ? "rgba(138,180,248,0.18)"
                    : "rgba(255,255,255,0.04)",
              }}
            >
              <div
                style={{
                  fontWeight: 600,
                  whiteSpace: "nowrap",
                  overflow: "hidden",
                  textOverflow: "ellipsis",
                }}
              >
                {p.name}
              </div>
              <div style={{ color: "#9aa0a6", fontSize: 11, marginTop: 2 }}>
                {p.node_count} 个节点 · {STATUS_LABELS[p.run_status] ?? p.run_status}
              </div>
            </div>
          ))
        )}
        <button
          style={{ ...btn, marginTop: 8 }}
          onClick={() => void refreshProjects()}
        >
          刷新列表
        </button>
      </div>

      {/* Canvas + toolbar */}
      <div style={{ flex: 1, display: "flex", flexDirection: "column", minWidth: 0 }}>
        <div
          style={{
            display: "flex",
            alignItems: "center",
            gap: 8,
            padding: "10px 12px",
            borderBottom: "1px solid rgba(255,255,255,0.1)",
            flexWrap: "wrap",
          }}
        >
          {project ? (
            <>
              <input
                style={{ ...input, width: 220 }}
                value={project.name}
                disabled={running}
                onChange={(e) =>
                  mutateProject((p) => {
                    p.name = e.target.value;
                  })
                }
              />
              <select
                style={{ ...input, width: 130 }}
                defaultValue="ai_image"
                id="open-studio-add-kind"
              >
                {Object.entries(KIND_LABELS).map(([kind, text]) => (
                  <option key={kind} value={kind}>
                    {text}
                  </option>
                ))}
              </select>
              <button
                style={btn}
                disabled={running}
                onClick={() => {
                  const sel = document.getElementById(
                    "open-studio-add-kind"
                  ) as HTMLSelectElement | null;
                  addNode(sel?.value ?? "text");
                }}
              >
                + 节点
              </button>
              <button style={btn} onClick={autoLayout}>
                自动排版
              </button>
              <button
                style={btn}
                disabled={store.busy || running}
                onClick={() => void saveProject()}
              >
                {store.dirty ? "保存 *" : "保存"}
              </button>
              <button
                style={{
                  ...btn,
                  background: "#8ab4f8",
                  color: "#202124",
                  fontWeight: 600,
                }}
                disabled={running}
                onClick={() => void runWorkflow("full_canvas")}
              >
                {running ? "运行中…" : "▶ 运行全部"}
              </button>
              <button
                style={btn}
                disabled={running || !selected}
                onClick={() =>
                  selected && void runWorkflow("downstream", selected.key)
                }
              >
                从选中节点运行
              </button>
              <button
                style={{ ...btn, marginLeft: "auto", color: "#f28b82" }}
                disabled={running}
                onClick={() => void deleteProject()}
              >
                删除项目
              </button>
            </>
          ) : (
            <span style={{ color: "#9aa0a6" }}>选择或新建一个工作流</span>
          )}
        </div>
        {store.error ? (
          <div
            style={{
              padding: "8px 12px",
              background: "rgba(242,139,130,0.15)",
              color: "#f28b82",
            }}
          >
            {store.error}
          </div>
        ) : null}
        {project?.last_error && project.run_status === "error" ? (
          <div
            style={{
              padding: "8px 12px",
              background: "rgba(242,139,130,0.1)",
              color: "#f28b82",
            }}
          >
            {project.last_error}
          </div>
        ) : null}
        <div style={{ flex: 1, minHeight: 0 }}>
          {project ? (
            <ReactFlow
              nodes={flowNodes}
              edges={flowEdges}
              nodeTypes={nodeTypes}
              onNodesChange={onNodesChange}
              onEdgesChange={onEdgesChange}
              onConnect={onConnect}
              onNodeClick={(_, node) => {
                store.selectedKey = node.id;
                emit();
              }}
              onPaneClick={() => {
                store.selectedKey = null;
                emit();
              }}
              deleteKeyCode={null}
              fitView
            >
              <Background />
              <Controls />
              <MiniMap />
            </ReactFlow>
          ) : (
            <div style={{ padding: 24, color: "#9aa0a6" }}>
              左侧选择工作流，或点「+ 新建」开始。
            </div>
          )}
        </div>
      </div>

      {/* Inspector */}
      {selected && project ? (
        <div
          style={{
            width: 300,
            flex: "0 0 300px",
            borderLeft: "1px solid rgba(255,255,255,0.1)",
            padding: 12,
            overflowY: "auto",
          }}
        >
          <div style={{ display: "flex", alignItems: "center" }}>
            <strong>
              {KIND_LABELS[selected.kind] ?? selected.kind} · {selected.key}
            </strong>
            <span style={{ marginLeft: "auto", color: "#9aa0a6", fontSize: 11 }}>
              {STATUS_LABELS[selected.status] ?? selected.status}
            </span>
          </div>
          <label style={label}>标题</label>
          <input
            style={input}
            value={selected.title}
            disabled={running}
            onChange={(e) =>
              mutateNode(selected.key, (n) => {
                n.title = e.target.value;
              })
            }
          />
          <label style={label}>类型</label>
          <select
            style={input}
            value={selected.kind}
            disabled={running}
            onChange={(e) =>
              mutateNode(selected.key, (n) => {
                n.kind = e.target.value;
              })
            }
          >
            {Object.entries(KIND_LABELS).map(([kind, text]) => (
              <option key={kind} value={kind}>
                {text}
              </option>
            ))}
          </select>
          <label style={label}>
            {selected.kind === "text" ? "文本内容" : "提示词"}
          </label>
          <textarea
            style={{ ...input, minHeight: 110, resize: "vertical" }}
            value={selected.prompt}
            disabled={running}
            onChange={(e) =>
              mutateNode(selected.key, (n) => {
                n.prompt = e.target.value;
              })
            }
          />
          {(selected.kind === "ai_image" || selected.kind === "ai_video") && (
            <>
              <label style={label}>画幅</label>
              <select
                style={input}
                value={selected.aspect_ratio ?? "16:9"}
                disabled={running}
                onChange={(e) =>
                  mutateNode(selected.key, (n) => {
                    n.aspect_ratio = e.target.value;
                  })
                }
              >
                {["16:9", "9:16", "1:1", "4:3", "3:4", "3:2", "2:3", "21:9"].map(
                  (ar) => (
                    <option key={ar} value={ar}>
                      {ar}
                    </option>
                  )
                )}
              </select>
            </>
          )}
          {selected.kind === "ai_image" && (
            <>
              <label style={label}>候选图数量</label>
              <input
                style={input}
                type="number"
                min={1}
                max={8}
                value={selected.candidate_count ?? 1}
                disabled={running}
                onChange={(e) =>
                  mutateNode(selected.key, (n) => {
                    n.candidate_count = Number(e.target.value) || 1;
                  })
                }
              />
            </>
          )}
          {selected.kind === "ai_video" && (
            <>
              <label style={label}>时长（秒）</label>
              <input
                style={input}
                type="number"
                min={1}
                max={600}
                value={selected.duration_secs ?? 10}
                disabled={running}
                onChange={(e) =>
                  mutateNode(selected.key, (n) => {
                    n.duration_secs = Number(e.target.value) || 10;
                  })
                }
              />
            </>
          )}
          {(selected.kind === "ai_write" ||
            selected.kind === "ai_image" ||
            selected.kind === "ai_video") && (
            <>
              <label style={label}>生成账号（Muse）</label>
              <select
                style={input}
                value={selected.account_uuid ?? ""}
                disabled={running}
                onChange={(e) =>
                  mutateNode(selected.key, (n) => {
                    n.account_uuid = e.target.value || null;
                  })
                }
              >
                <option value="">自动（第一个在线账号）</option>
                {store.accounts.map((a) => (
                  <option key={a.uuid} value={a.uuid}>
                    {a.alias}
                    {a.authState === "logged_out" ? "（已登出）" : ""}
                  </option>
                ))}
              </select>
            </>
          )}
          {(selected.kind === "asset" ||
            selected.kind === "ai_image" ||
            selected.kind === "ai_video") && (
            <>
              <label style={label}>参考素材</label>
              <div style={{ color: "#9aa0a6", fontSize: 11, marginBottom: 6 }}>
                {selected.image_path ?? "未导入"}
              </div>
              <input
                ref={fileInputRef}
                type="file"
                accept="image/*,video/*"
                style={{ display: "none" }}
                onChange={(e) => {
                  const file = e.target.files?.[0];
                  if (file) void importAsset(file);
                  e.target.value = "";
                }}
              />
              <button
                style={btn}
                disabled={running}
                onClick={() => fileInputRef.current?.click()}
              >
                导入参考图/视频
              </button>
            </>
          )}
          <div style={{ display: "flex", gap: 8, marginTop: 14 }}>
            <button
              style={btn}
              disabled={running}
              onClick={() => void runWorkflow("single_node", selected.key)}
            >
              只运行此节点
            </button>
            <button
              style={{ ...btn, color: "#f28b82" }}
              disabled={running}
              onClick={deleteSelected}
            >
              删除节点
            </button>
          </div>
          {selected.error ? (
            <div style={{ marginTop: 12, color: "#f28b82" }}>{selected.error}</div>
          ) : null}
          {previewFiles.length > 0 && (
            <>
              <label style={label}>素材与产物</label>
              {previewFiles.map((rel) => {
                const url = store.previews.get(`${project.id}:${rel}`);
                const isVideo = /\.(mp4|mov|webm)$/i.test(rel);
                const isImage = /\.(png|jpe?g|webp|gif|bmp)$/i.test(rel);
                return (
                  <div key={rel} style={{ marginBottom: 10 }}>
                    <div
                      style={{
                        color: "#9aa0a6",
                        fontSize: 11,
                        marginBottom: 4,
                        wordBreak: "break-all",
                      }}
                    >
                      {rel}
                    </div>
                    {url && isImage ? (
                      <img
                        src={url}
                        alt={rel}
                        style={{ width: "100%", borderRadius: 10 }}
                      />
                    ) : url && isVideo ? (
                      <video
                        src={url}
                        controls
                        style={{ width: "100%", borderRadius: 10 }}
                      />
                    ) : null}
                  </div>
                );
              })}
            </>
          )}
          {selected.output_text ? (
            <>
              <label style={label}>输出文本</label>
              <pre
                style={{
                  whiteSpace: "pre-wrap",
                  wordBreak: "break-word",
                  background: "rgba(255,255,255,0.05)",
                  borderRadius: 10,
                  padding: 10,
                  fontSize: 12,
                  maxHeight: 320,
                  overflowY: "auto",
                }}
              >
                {selected.output_text}
              </pre>
            </>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
