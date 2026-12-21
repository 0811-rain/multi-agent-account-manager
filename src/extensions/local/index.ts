import { createRoot, type Root } from "react-dom/client";
import { createElement } from "react";
import type {
  DesktopExtension,
  DesktopExtensionContext,
} from "../index";
import {
  StudioApp,
  createProject,
  setStudioAccounts,
  setStudioToast,
} from "./StudioApp";

const TAB_ID = "open-studio";

let root: Root | null = null;
let mountedContainer: HTMLElement | null = null;

function syncContext(ctx: DesktopExtensionContext) {
  setStudioAccounts(
    ctx.snapshot.accounts
      .filter((a) => a.providerId === "muse")
      .map((a) => ({
        uuid: a.uuid,
        alias: a.alias,
        authState: a.authState,
      }))
  );
  setStudioToast(ctx.showToast);
}

function mountIfNeeded(ctx: DesktopExtensionContext) {
  syncContext(ctx);
  const container =
    document.getElementById("open-studio-root") ??
    document.getElementById("open-studio-split-root");
  if (!container) {
    if (root) {
      root.unmount();
      root = null;
      mountedContainer = null;
    }
    return;
  }
  if (root && mountedContainer === container) {
    return;
  }
  if (root) {
    root.unmount();
  }
  mountedContainer = container;
  root = createRoot(container);
  root.render(createElement(StudioApp));
}

const extension: DesktopExtension = {
  id: "open-studio",
  desktopTabs: [
    {
      id: TAB_ID,
      label: () => "创作工作台",
      railLabel: () => "工作台",
      railAriaLabel: () => "创作工作台",
      railIconSvg:
        '<svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="1.8"><rect x="3" y="3" width="7" height="7" rx="2"/><rect x="14" y="14" width="7" height="7" rx="2"/><path d="M10 6.5h6a2 2 0 0 1 2 2V14M14 17.5H8a2 2 0 0 1-2-2V10"/></svg>',
      searchPlaceholder: () => "搜索工作流",
      plusTitle: () => "新建工作流",
      hidesNativeWebview: true,
      fullWidthStage: true,
      renderList: () =>
        '<div style="padding:12px;color:#9aa0a6">创作工作台项目在画布区管理。</div>',
      renderStage: () =>
        '<div id="open-studio-root" style="height:100%;min-height:0"></div>',
      // Split workspace: left AI chats + right creative studio canvas
      // side by side, using the host split framework.
      renderSplitStage: () =>
        '<div id="open-studio-split-root" style="height:100%;min-height:0"></div>',
      onPlusClick: (ctx) => {
        syncContext(ctx);
        ctx.setActiveTab(TAB_ID);
        void createProject();
      },
    },
  ],
  bindEvents: (ctx) => {
    mountIfNeeded(ctx);
  },
  patchOnSnapshot: (prev, ctx) => {
    // While the studio tab is active, absorb snapshot updates ourselves
    // so the host does not tear down the canvas (and in-progress edits)
    // on every quota/account refresh. A new host notice still forces a
    // full render so toasts are not swallowed.
    if (ctx.activeTab !== TAB_ID) {
      return false;
    }
    if (ctx.snapshot.notice && ctx.snapshot.notice !== prev.notice) {
      return false;
    }
    syncContext(ctx);
    return true;
  },
};

export default extension;
