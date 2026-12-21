import { invoke } from "@tauri-apps/api/core";
import type {
  DesktopExtension,
  DesktopExtensionContext,
  DesktopExtensionRailItem,
} from "../index";

// Open re-implementation of the original split-workspace right pane:
// left = AI assistant chats, right = social platform accounts.
// The original right pane is a closed-source fingerprint-browser
// extension; this version keeps the same layout/semantics (account
// list + stage + right rail) with locally stored accounts and an
// embedded page view. It does NOT provide fingerprint isolation.

interface SocialAccount {
  id: string;
  platform: string;
  name: string;
  url: string;
  note: string;
}

const PLATFORMS: Record<string, { label: string; url: string; color: string }> = {
  tiktok: { label: "TikTok", url: "https://www.tiktok.com/", color: "#69c9d0" },
  whatsapp: { label: "WhatsApp", url: "https://web.whatsapp.com/", color: "#25d366" },
  telegram: { label: "Telegram", url: "https://web.telegram.org/", color: "#229ed9" },
  instagram: { label: "Instagram", url: "https://www.instagram.com/", color: "#e1306c" },
  facebook: { label: "Facebook", url: "https://www.facebook.com/", color: "#1877f2" },
  x: { label: "X", url: "https://x.com/", color: "#e8eaed" },
  custom: { label: "自定义站点", url: "", color: "#fdd663" },
};

const ACCOUNTS_KEY = "maam_open_social_accounts_v1";
const SELECTED_KEY = "maam_open_social_selected_v1";

function loadAccounts(): SocialAccount[] {
  try {
    const raw = localStorage.getItem(ACCOUNTS_KEY);
    const parsed = raw ? (JSON.parse(raw) as SocialAccount[]) : [];
    return Array.isArray(parsed) ? parsed : [];
  } catch {
    return [];
  }
}

function saveAccounts(accounts: SocialAccount[]) {
  try {
    localStorage.setItem(ACCOUNTS_KEY, JSON.stringify(accounts));
  } catch {}
}

function selectedId(): string | null {
  try {
    return localStorage.getItem(SELECTED_KEY);
  } catch {
    return null;
  }
}

function setSelectedId(id: string | null) {
  try {
    if (id) localStorage.setItem(SELECTED_KEY, id);
    else localStorage.removeItem(SELECTED_KEY);
  } catch {}
}

function currentAccount(): SocialAccount | null {
  const accounts = loadAccounts();
  return accounts.find((a) => a.id === selectedId()) ?? accounts[0] ?? null;
}

function esc(s: string): string {
  return s
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");
}

function platformOf(a: SocialAccount) {
  return PLATFORMS[a.platform] ?? PLATFORMS.custom;
}

function promptAccount(existing: SocialAccount | null): SocialAccount | null {
  const keys = Object.keys(PLATFORMS);
  const platformInput = window.prompt(
    `平台（输入序号或名称）：\n${keys
      .map((k, i) => `${i + 1}. ${PLATFORMS[k].label}`)
      .join("\n")}`,
    existing ? PLATFORMS[existing.platform]?.label ?? existing.platform : "TikTok"
  );
  if (platformInput === null) return null;
  const byIndex = keys[Number(platformInput.trim()) - 1];
  const byName = keys.find(
    (k) =>
      k === platformInput.trim().toLowerCase() ||
      PLATFORMS[k].label.toLowerCase() === platformInput.trim().toLowerCase()
  );
  const platform = byIndex ?? byName ?? "custom";
  const name = window.prompt(
    "账号名称/备注名",
    existing?.name ?? PLATFORMS[platform].label
  );
  if (name === null) return null;
  const url = window.prompt(
    "打开地址（URL）",
    existing?.url ?? PLATFORMS[platform].url
  );
  if (url === null) return null;
  const note = window.prompt("备注（可空）", existing?.note ?? "");
  if (note === null) return null;
  const finalUrl = url.trim() || PLATFORMS[platform].url;
  if (!/^https?:\/\//i.test(finalUrl)) {
    window.alert("地址需以 http:// 或 https:// 开头");
    return null;
  }
  return {
    id: existing?.id ?? `soc-${Date.now().toString(36)}`,
    platform,
    name: name.trim() || PLATFORMS[platform].label,
    url: finalUrl,
    note: note.trim(),
  };
}

function addAccount(ctx: DesktopExtensionContext) {
  const account = promptAccount(null);
  if (!account) return;
  const accounts = loadAccounts();
  accounts.push(account);
  saveAccounts(accounts);
  setSelectedId(account.id);
  ctx.showToast(`已添加社交账号「${account.name}」`);
  ctx.rerender();
}

function editCurrent(ctx: DesktopExtensionContext) {
  const current = currentAccount();
  if (!current) {
    addAccount(ctx);
    return;
  }
  const updated = promptAccount(current);
  if (!updated) return;
  saveAccounts(loadAccounts().map((a) => (a.id === current.id ? updated : a)));
  ctx.showToast("社交账号已更新");
  ctx.rerender();
}

function deleteCurrent(ctx: DesktopExtensionContext) {
  const current = currentAccount();
  if (!current) return;
  if (!window.confirm(`删除社交账号「${current.name}」？`)) return;
  const rest = loadAccounts().filter((a) => a.id !== current.id);
  saveAccounts(rest);
  setSelectedId(rest[0]?.id ?? null);
  ctx.rerender();
}

function renderList(ctx: DesktopExtensionContext): string {
  const q = (ctx.searchQuery ?? "").trim().toLowerCase();
  const accounts = loadAccounts().filter(
    (a) =>
      !q ||
      a.name.toLowerCase().includes(q) ||
      platformOf(a).label.toLowerCase().includes(q) ||
      a.note.toLowerCase().includes(q) ||
      a.url.toLowerCase().includes(q)
  );
  if (accounts.length === 0) {
    return `<div style="padding:16px;color:#9aa0a6;line-height:1.7">
      暂无社交账号，点击右上角「+」添加。<br/>
      支持 TikTok、WhatsApp、Telegram、Instagram、Facebook、X 及自定义站点。
    </div>`;
  }
  const current = currentAccount();
  return accounts
    .map((a) => {
      const p = platformOf(a);
      const active = current?.id === a.id;
      return `<div data-open-social-id="${esc(a.id)}" style="display:flex;gap:10px;align-items:center;padding:10px 12px;margin:6px 8px;border-radius:12px;cursor:pointer;background:${
        active ? "rgba(138,180,248,0.18)" : "rgba(255,255,255,0.04)"
      }">
        <span style="flex:0 0 34px;width:34px;height:34px;border-radius:50%;display:flex;align-items:center;justify-content:center;background:${p.color};color:#202124;font-weight:700">${esc(
          p.label.slice(0, 1)
        )}</span>
        <span style="min-width:0">
          <span style="display:block;font-weight:600;color:#e8eaed;white-space:nowrap;overflow:hidden;text-overflow:ellipsis">${esc(a.name)}</span>
          <span style="display:block;color:#9aa0a6;font-size:11px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis">${esc(p.label)}${a.note ? ` · ${esc(a.note)}` : ""}</span>
        </span>
      </div>`;
    })
    .join("");
}

function renderStage(): string {
  const current = currentAccount();
  if (!current) {
    return `<div style="height:100%;display:flex;flex-direction:column;align-items:center;justify-content:center;gap:10px;color:#9aa0a6;padding:24px;text-align:center;line-height:1.7">
      <div style="font-size:15px;color:#e8eaed;font-weight:600">社交平台</div>
      <div>右侧是社交账号区：点右上角「+」添加 TikTok / WhatsApp / Telegram / Instagram / Facebook / X 或自定义站点账号，左侧继续和 AI 对话。</div>
      <div style="font-size:12px">开源版不含原版闭源指纹隔离；部分站点禁止内嵌打开时，可用「外部打开」。</div>
    </div>`;
  }
  const p = platformOf(current);
  return `<div style="height:100%;display:flex;flex-direction:column;min-height:0">
    <div style="display:flex;align-items:center;gap:8px;padding:8px 12px;border-bottom:1px solid rgba(255,255,255,0.1)">
      <span style="width:10px;height:10px;border-radius:50%;background:${p.color}"></span>
      <strong style="color:#e8eaed">${esc(current.name)}</strong>
      <span style="color:#9aa0a6;font-size:11px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis">${esc(current.url)}</span>
      <span style="margin-left:auto;display:flex;gap:6px">
        <button data-open-social-external="1" style="background:rgba(255,255,255,0.08);color:#e8eaed;border:1px solid rgba(255,255,255,0.16);border-radius:8px;padding:4px 10px;cursor:pointer;font-size:12px">外部打开</button>
        <button data-open-social-edit="1" style="background:rgba(255,255,255,0.08);color:#e8eaed;border:1px solid rgba(255,255,255,0.16);border-radius:8px;padding:4px 10px;cursor:pointer;font-size:12px">编辑</button>
        <button data-open-social-delete="1" style="background:rgba(255,255,255,0.08);color:#f28b82;border:1px solid rgba(255,255,255,0.16);border-radius:8px;padding:4px 10px;cursor:pointer;font-size:12px">删除</button>
      </span>
    </div>
    <iframe src="${esc(current.url)}" title="${esc(current.name)}"
      sandbox="allow-scripts allow-same-origin allow-forms allow-popups allow-modals"
      referrerpolicy="no-referrer"
      style="flex:1;width:100%;border:0;background:#fff;min-height:0"></iframe>
    <div style="padding:6px 12px;color:#9aa0a6;font-size:11px;border-top:1px solid rgba(255,255,255,0.08)">
      若页面空白，多为站点禁止内嵌（X-Frame-Options），点「外部打开」。开源版无指纹隔离，登录态与本机浏览器环境相关。
    </div>
  </div>`;
}

const socialExtension: DesktopExtension = {
  id: "open-social",
  desktopTabs: [
    {
      id: "open-social",
      label: () => "社交平台",
      railLabel: () => "社交",
      railAriaLabel: () => "社交平台",
      railIconSvg:
        '<svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="1.8"><circle cx="9" cy="8" r="3.2"/><path d="M3.5 19c.6-3 2.7-4.5 5.5-4.5S13.9 16 14.5 19"/><circle cx="17" cy="9" r="2.4"/><path d="M16.5 14.7c2 .2 3.5 1.6 4 4.3"/></svg>',
      searchPlaceholder: () => "搜索社交账号、平台或备注...",
      plusTitle: () => "添加社交账号",
      renderList,
      renderStage,
      renderSplitStage: renderStage,
      renderRailItems: (): DesktopExtensionRailItem[] => {
        const current = currentAccount();
        return loadAccounts().map((a) => {
          const p = platformOf(a);
          const active = current?.id === a.id;
          return {
            html: `<button data-open-social-id="${esc(a.id)}" title="${esc(a.name)} · ${esc(p.label)}" aria-label="${esc(a.name)}" type="button" style="width:38px;height:38px;border-radius:50%;border:2px solid ${
              active ? "#8ab4f8" : "transparent"
            };background:${p.color};color:#202124;font-weight:700;cursor:pointer;margin:3px auto;display:block">${esc(
              p.label.slice(0, 1)
            )}</button>`,
          };
        });
      },
      onPlusClick: addAccount,
    },
  ],
  bindEvents: (ctx) => {
    document
      .querySelectorAll<HTMLElement>("[data-open-social-id]")
      .forEach((el) => {
        el.addEventListener("click", () => {
          setSelectedId(el.dataset.openSocialId ?? null);
          ctx.ensureSplitRightVisible?.();
          ctx.rerender();
        });
      });
    document
      .querySelector("#fp-split-rail-new-btn")
      ?.addEventListener("click", () => addAccount(ctx));
    document
      .querySelector("#fp-split-rail-edit-btn")
      ?.addEventListener("click", () => editCurrent(ctx));
    document
      .querySelector("[data-open-social-edit]")
      ?.addEventListener("click", () => editCurrent(ctx));
    document
      .querySelector("[data-open-social-delete]")
      ?.addEventListener("click", () => deleteCurrent(ctx));
    document
      .querySelector("[data-open-social-external]")
      ?.addEventListener("click", () => {
        const current = currentAccount();
        if (current) {
          void invoke("open_external_url", { url: current.url }).catch(() =>
            window.open(current.url, "_blank")
          );
        }
      });
  },
};

export default socialExtension;
