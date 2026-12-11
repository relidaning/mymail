const state = {
  accounts: [],
  mailboxes: [],
  collapsedAccounts: new Set(),
  counts: { all_inboxes_unread: 0, all_flagged: 0, all_unread: 0 },
  scope: "all_inboxes",
  filter: "all",
  search: "",
  messages: [],
  selectedId: null,
  selectedDetail: null,
  theme: { mode: "light", is_dark: false, accent_color: "#007AFF", source: "ios-default" },
  composeReplyTo: null,
  metricsDays: 7,
  metricsBucket: 60,
  metricsOp: "",
};

const SMART_MAILBOXES = {
  all: { scope: "all_inboxes", name: "All Inboxes", role: "inbox", color: "blue", countKey: "all_inboxes_unread" },
  unread: { scope: "all_unread", name: "Unread", role: "inbox", color: "blue", countKey: "all_unread" },
  flagged: { scope: "all_flagged", name: "Flagged", role: "flagged", color: "orange", countKey: "all_flagged" },
};

const pendingCalls = new Map();
let nextReqId = 1;
let selectSeq = 0;
let listSeq = 0;
let searchTimer = null;
let removingAccount = false;

function rpc(action, payload = {}) {
  const id = nextReqId++;
  return new Promise((resolve, reject) => {
    pendingCalls.set(id, { resolve, reject });
    window.ipc.postMessage(JSON.stringify({ id, action, payload }));
  });
}

window.__mymailIpcReply = function (msg) {
  const entry = pendingCalls.get(msg.id);
  if (!entry) return;
  pendingCalls.delete(msg.id);
  if (msg.ok) {
    entry.resolve(msg.data);
  } else {
    entry.reject(new Error(msg.error || "Unknown error"));
  }
};

let lastFocusRefreshAt = 0;

window.__mymailEvent = function (ev) {
  if (ev.type === "sync_complete") {
    document.getElementById("sync-icon").classList.remove("spinning");
    document.getElementById("sync-status").textContent = ev.summary || "Synced";
    refreshAll();
  } else if (ev.type === "sync_error") {
    document.getElementById("sync-icon").classList.remove("spinning");
    document.getElementById("sync-status").textContent = ev.error || "Sync failed";
    showToast(ev.error || "Sync failed");
  } else if (ev.type === "window_focused") {
    const now = Date.now();
    if (now - lastFocusRefreshAt > 2000) {
      lastFocusRefreshAt = now;
      refreshAll();
    }
  }
};

const PRESETS = {
  icloud: { imap_host: "imap.mail.me.com", imap_port: 993, imap_tls: "true", smtp_host: "smtp.mail.me.com", smtp_port: 587, smtp_tls: "starttls" },
  gmail: { imap_host: "imap.gmail.com", imap_port: 993, imap_tls: "true", smtp_host: "smtp.gmail.com", smtp_port: 587, smtp_tls: "starttls" },
  fastmail: { imap_host: "imap.fastmail.com", imap_port: 993, imap_tls: "true", smtp_host: "smtp.fastmail.com", smtp_port: 465, smtp_tls: "tls" },
  qq: { imap_host: "imap.qq.com", imap_port: 993, imap_tls: "true", smtp_host: "smtp.qq.com", smtp_port: 465, smtp_tls: "tls" },
  "163": { imap_host: "imap.163.com", imap_port: 993, imap_tls: "true", smtp_host: "smtp.163.com", smtp_port: 465, smtp_tls: "tls" },
  custom: { imap_host: "", imap_port: 993, imap_tls: "true", smtp_host: "", smtp_port: 587, smtp_tls: "starttls" },
};

function esc(str) {
  return String(str ?? "")
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");
}

function initials(name, email) {
  const src = (name || email || "?").trim();
  const parts = src.split(/\s+/).filter(Boolean);
  if (parts.length >= 2) {
    return (parts[0][0] + parts[1][0]).toUpperCase();
  }
  return src.slice(0, 2).toUpperCase();
}

function formatShortDate(iso) {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return "";
  const now = new Date();
  const sameDay = d.toDateString() === now.toDateString();
  if (sameDay) {
    return d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  }
  const diffDays = (now - d) / (1000 * 60 * 60 * 24);
  if (diffDays < 7) {
    return d.toLocaleDateString([], { weekday: "short" });
  }
  return d.toLocaleDateString([], { month: "short", day: "numeric" });
}

function formatBytes(bytes) {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

function showToast(msg) {
  const el = document.getElementById("toast");
  el.textContent = msg;
  el.classList.remove("hidden");
  clearTimeout(showToast._timer);
  showToast._timer = setTimeout(() => el.classList.add("hidden"), 2800);
}

function applyTheme(theme) {
  state.theme = theme;
  document.body.classList.toggle("theme-dark", Boolean(theme.is_dark));
  if (theme.accent_color) {
    document.documentElement.style.setProperty("--accent", theme.accent_color);
  }
}

function mailboxIconSvg(role) {
  switch (role) {
    case "inbox":
      return '<svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2"><polyline points="22 12 16 12 14 15 10 15 8 12 2 12"></polyline><path d="M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z"></path></svg>';
    case "flagged":
      return '<svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2"><path d="M4 15s1-1 4-1 5 2 8 2 4-1 4-1V3s-1 1-4 1-5-2-8-2-4 1-4 1z"></path><line x1="4" y1="22" x2="4" y2="15"></line></svg>';
    case "sent":
      return '<svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2"><line x1="22" y1="2" x2="11" y2="13"></line><polygon points="22 2 15 22 11 13 2 9 22 2"></polygon></svg>';
    case "drafts":
      return '<svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2"><path d="M12 20h9"></path><path d="M16.5 3.5a2.12 2.12 0 0 1 3 3L7 19l-4 1 1-4Z"></path></svg>';
    case "archive":
      return '<svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2"><rect width="20" height="5" x="2" y="3" rx="1"></rect><path d="M4 8v11a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8"></path></svg>';
    case "trash":
      return '<svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2"><path d="M3 6h18"></path><path d="M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6"></path></svg>';
    default:
      return '<svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2"><path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z"></path></svg>';
  }
}

function renderSidebar() {
  document.getElementById("smart-mailboxes").innerHTML = Object.entries(SMART_MAILBOXES)
    .map(
      ([filter, item]) => `
      <button class="mb-row ${state.scope === "all_inboxes" && state.filter === filter ? "active" : ""}" data-smart-filter="${filter}">
        <span class="mb-left">
          <span class="mb-icon ${item.color}">${mailboxIconSvg(item.role)}</span>
          <span class="mb-name">${esc(item.name)}</span>
        </span>
        <span class="mb-count">${state.counts[item.countKey] || ""}</span>
      </button>`
    )
    .join("");

  const hasDemo = state.accounts.some((a) => a.is_demo);
  document.getElementById("demo-pill").classList.toggle("hidden", !hasDemo);

  const accHtml = state.accounts
    .map((acc) => {
      const mbs = state.mailboxes.filter((m) => m.account_id === acc.id);
      if (mbs.length === 0) return `<div class="group-label">${esc(acc.label)}</div>`;

      const accountId = esc(acc.id);
      const folderListId = `account-folders-${accountId}`;
      const collapsed = state.collapsedAccounts.has(acc.id);
      const rows = mbs
        .map(
          (m) => `
        <button class="mb-row ${state.scope === m.id ? "active" : ""}" data-scope="${esc(m.id)}" data-title="${esc(acc.label + " — " + m.name)}">
          <span class="mb-left">
            <span class="mb-icon ${m.role === "inbox" ? "blue" : "neutral"}">${mailboxIconSvg(m.role)}</span>
            <span class="mb-name">${esc(m.name)}</span>
          </span>
          <span class="mb-count">${m.unread_count > 0 ? m.unread_count : ""}</span>
        </button>`
        )
        .join("");
      return `
        <button type="button" class="group-label account-toggle" data-toggle-account="${accountId}"
          aria-expanded="${!collapsed}" aria-controls="${folderListId}">
          <span class="mb-name">${esc(acc.label)}</span>
          <svg viewBox="0 0 16 16" width="14" height="14" fill="none" stroke="currentColor"
            stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="m4 6 4 4 4-4"></path>
          </svg>
        </button>
        <div class="grouped-card" id="${folderListId}"${collapsed ? " hidden" : ""}>${rows}</div>`;
    })
    .join("");

  document.getElementById("accounts-container").innerHTML = accHtml;
}

function renderAccountSettings() {
  document.getElementById("settings-account-empty").classList.toggle("hidden", state.accounts.length > 0);
  document.getElementById("settings-account-list").innerHTML = state.accounts.map((account) => `
    <li class="settings-account-row">
      <div>
        <div class="settings-account-name">${esc(account.label)}</div>
        ${account.email !== account.label ? `<div class="settings-account-email">${esc(account.email)}</div>` : ""}
      </div>
      <button type="button" class="danger-text-btn" data-del-account="${esc(account.id)}"
        aria-label="Remove ${esc(account.label)} ${esc(account.email)}">Remove</button>
    </li>`).join("");
}

function showAccountSettingsView(adding) {
  document.getElementById("settings-accounts").classList.toggle("hidden", adding);
  document.getElementById("settings-add-account").classList.toggle("hidden", !adding);
  document.getElementById("modal-settings").setAttribute("aria-labelledby", adding ? "add-account-title" : "settings-title");
  document.getElementById(adding ? "acc-label" : "btn-add-account").focus();
}

async function removeAccount(account) {
  if (removingAccount || !window.confirm(`Remove ${account.label} (${account.email}) from MyMail?`)) return;
  const feedback = document.getElementById("settings-feedback");
  removingAccount = true;
  feedback.textContent = "";
  try {
    if (account.is_demo) {
      await rpc("clear_demo");
    } else {
      await rpc("delete_account", { account_id: account.id });
    }
    await refreshAll();
    renderAccountSettings();
    if (document.getElementById("modal-settings").open) {
      document.getElementById("btn-add-account").focus();
    }
    feedback.textContent = account.is_demo ? "Preview mail removed." : "Account removed.";
  } catch (err) {
    feedback.textContent = err.message;
  } finally {
    removingAccount = false;
  }
}

function updateSelectedRowDom(prevId, nextId) {
  const list = document.getElementById("message-list");
  if (prevId) {
    for (const row of list.querySelectorAll(".msg-row.selected")) {
      row.classList.remove("selected");
    }
  }
  if (nextId) {
    const target = [...list.querySelectorAll(".msg-row")].find(
      (r) => r.dataset.msgId === nextId
    );
    if (target) {
      target.classList.add("selected");
      target.scrollIntoView({ block: "nearest" });
    }
  }
}

function markRowReadDom(id) {
  const list = document.getElementById("message-list");
  const target = [...list.querySelectorAll(".msg-row")].find(
    (r) => r.dataset.msgId === id
  );
  if (!target) return;
  target.classList.remove("unread");
  target.classList.add("read");
  const dot = target.querySelector(".unread-dot");
  if (dot) dot.remove();
}

function renderMessageList() {
  const el = document.getElementById("message-list");
  document.getElementById("mailbox-subtitle").textContent = `${state.messages.length} message${state.messages.length === 1 ? "" : "s"}`;

  if (state.messages.length === 0) {
    el.innerHTML = `<div class="list-empty">No messages in this view</div>`;
    return;
  }

  el.innerHTML = state.messages
    .map((m) => {
      const selected = m.id === state.selectedId ? "selected" : "";
      const readCls = m.is_read ? "read" : "unread";
      return `
        <div class="msg-row ${selected} ${readCls}" data-msg-id="${esc(m.id)}">
          <div class="unread-dot-col">${m.is_read ? "" : '<span class="unread-dot"></span>'}</div>
          <div class="avatar-circle">${esc(initials(m.from_name, m.from_addr))}</div>
          <div class="msg-content">
            <div class="msg-top-line">
              <span class="msg-sender">${esc(m.from_name || m.from_addr)}</span>
              <span class="msg-time">
                ${m.is_flagged ? '<span class="flag-dot">⚑</span>' : ""}
                ${m.has_attachments ? '<span title="Attachments">📎</span>' : ""}
                <span>${esc(formatShortDate(m.date_iso))}</span>
              </span>
            </div>
            <div class="msg-subject-line">
              <span class="msg-subject">${esc(m.subject)}</span>
            </div>
            <div class="msg-snippet">${esc(m.snippet)}</div>
          </div>
        </div>`;
    })
    .join("");
}

function renderReader() {
  const detail = state.selectedDetail;
  const emptyEl = document.getElementById("reader-empty");
  const contentEl = document.getElementById("reader-content");
  const actionIds = ["btn-reply", "btn-reply-all", "btn-forward", "btn-toggle-read", "btn-toggle-flag", "btn-archive", "btn-trash"];

  if (!detail) {
    emptyEl.classList.remove("hidden");
    contentEl.classList.add("hidden");
    const frame = document.getElementById("detail-html-frame");
    frame.dataset.msgId = "";
    frame.srcdoc = "";
    actionIds.forEach((id) => (document.getElementById(id).disabled = true));
    return;
  }

  emptyEl.classList.add("hidden");
  contentEl.classList.remove("hidden");
  actionIds.forEach((id) => (document.getElementById(id).disabled = false));

  const s = detail.summary;
  document.getElementById("detail-avatar").textContent = initials(s.from_name, s.from_addr);
  document.getElementById("detail-from-name").textContent = s.from_name || s.from_addr;
  document.getElementById("detail-from-addr").textContent = s.from_addr;
  document.getElementById("detail-date").textContent = new Date(s.date_iso).toLocaleString();
  document.getElementById("detail-to-line").textContent = `To: ${s.to_addrs || "(undisclosed)"}`;

  const ccEl = document.getElementById("detail-cc-line");
  if (s.cc_addrs) {
    ccEl.textContent = `Cc: ${s.cc_addrs}`;
    ccEl.classList.remove("hidden");
  } else {
    ccEl.classList.add("hidden");
  }

  document.getElementById("detail-subject").textContent = s.subject;

  const attStrip = document.getElementById("detail-attachments");
  if (detail.attachments && detail.attachments.length > 0) {
    attStrip.innerHTML = detail.attachments
      .map((a) => `<span class="att-chip">📎 ${esc(a.filename)} (${formatBytes(a.size_bytes)})</span>`)
      .join("");
    attStrip.classList.remove("hidden");
  } else {
    attStrip.classList.add("hidden");
  }

  const flagBtn = document.getElementById("btn-toggle-flag");
  flagBtn.style.color = s.is_flagged ? "var(--orange)" : "var(--accent)";

  const frame = document.getElementById("detail-html-frame");
  const textEl = document.getElementById("detail-text-body");
  if (detail.html_body) {
    frame.classList.remove("hidden");
    textEl.classList.add("hidden");
    if (frame.dataset.msgId !== s.id) {
      frame.dataset.msgId = s.id;
      const wrappedHtml = `<!DOCTYPE html><html><head><meta charset="utf-8"><style>body{margin:12px;font-family:-apple-system,BlinkMacSystemFont,sans-serif;font-size:14.5px;line-height:1.55;color:#1c1c1e;background:#fff;}img{max-width:100%;height:auto;}pre,code{white-space:pre-wrap;}</style></head><body>${detail.html_body}</body></html>`;
      frame.srcdoc = wrappedHtml;
      frame.onload = () => {
        try {
          const h = frame.contentDocument?.documentElement?.scrollHeight || 360;
          frame.style.height = `${Math.max(260, Math.min(h + 24, 1600))}px`;
        } catch (_) {
          frame.style.height = "460px";
        }
      };
    }
  } else {
    frame.classList.add("hidden");
    frame.dataset.msgId = "";
    frame.srcdoc = "";
    textEl.classList.remove("hidden");
    textEl.textContent = detail.text_body || "";
  }
}

async function selectMessage(id) {
  const prevId = state.selectedId;
  const seq = ++selectSeq;
  state.selectedId = id;
  updateSelectedRowDom(prevId, id);

  const detail = await rpc("get_message", { id });
  if (seq !== selectSeq) return;
  const messageChanged = detail?.summary.id !== state.selectedDetail?.summary.id;
  state.selectedDetail = detail;
  renderReader();
  if (messageChanged) {
    document.getElementById("reader-content").scrollTop = 0;
  }

  if (detail && !detail.summary.is_read) {
    detail.summary.is_read = true;
    const item = state.messages.find((m) => m.id === id);
    if (item) item.is_read = true;
    markRowReadDom(id);
    rpc("set_read", { id, is_read: true })
      .then(() => refreshSidebarOnly())
      .catch((err) => console.error(err));
  }
}

async function refreshSidebarOnly() {
  const data = await rpc("get_sidebar_state");
  if (state.mailboxes.some((m) => m.id === state.scope) && !data.mailboxes.some((m) => m.id === state.scope)) {
    state.scope = "all_inboxes";
    renderMessageFilter();
  }
  state.accounts = data.accounts;
  state.mailboxes = data.mailboxes;
  state.counts = data.counts;
  renderSidebar();
}

function renderMessageFilter() {
  for (const button of document.querySelectorAll("[data-filter]")) {
    const active = button.dataset.filter === state.filter;
    button.classList.toggle("active", active);
    button.setAttribute("aria-pressed", String(active));
  }
  if (state.scope === "all_inboxes") {
    document.getElementById("mailbox-title").textContent = SMART_MAILBOXES[state.filter].name;
  }
}

async function loadMessages() {
  const seq = ++listSeq;
  const smart = state.scope === "all_inboxes" ? SMART_MAILBOXES[state.filter] : null;
  const rows = await rpc("list_messages", {
    scope: smart?.scope ?? state.scope,
    filter: smart ? "all" : state.filter,
    search: state.search,
  });
  if (seq !== listSeq) return;
  state.messages = rows;
  if (state.selectedId && !state.messages.some((m) => m.id === state.selectedId)) {
    selectSeq++;
    state.selectedId = null;
    state.selectedDetail = null;
  }
  renderMessageList();
  renderReader();
}

async function refreshAll() {
  await refreshSidebarOnly();
  await loadMessages();
}

function openCompose(mode = "new") {
  const sel = document.getElementById("compose-account");
  sel.innerHTML = state.accounts
    .map((account) => {
      const sender = account.label === account.email ? account.email : `${account.email} — ${account.label}`;
      return `<option value="${esc(account.id)}">${esc(sender)}</option>`;
    })
    .join("");
  if (state.accounts.length === 0) {
    showToast("Add an account in Settings first");
    return;
  }

  const d = state.selectedDetail;
  let title = "New Message";
  let to = "";
  let cc = "";
  let subject = "";
  let body = "";
  state.composeReplyTo = null;

  if (mode !== "new" && d) {
    sel.value = d.summary.account_id;
    const quote = `\n\n--- On ${new Date(d.summary.date_iso).toLocaleString()}, ${d.summary.from_name} <${d.summary.from_addr}> wrote:\n${d.text_body}`;
    if (mode === "reply") {
      title = "Reply";
      to = d.summary.from_addr;
      subject = d.summary.subject.startsWith("Re:") ? d.summary.subject : `Re: ${d.summary.subject}`;
      body = quote;
      state.composeReplyTo = d.summary.message_id;
    } else if (mode === "reply_all") {
      title = "Reply All";
      to = d.summary.from_addr;
      cc = d.summary.cc_addrs;
      subject = d.summary.subject.startsWith("Re:") ? d.summary.subject : `Re: ${d.summary.subject}`;
      body = quote;
      state.composeReplyTo = d.summary.message_id;
    } else if (mode === "forward") {
      title = "Forward";
      subject = d.summary.subject.startsWith("Fwd:") ? d.summary.subject : `Fwd: ${d.summary.subject}`;
      body = quote;
    }
  }

  document.getElementById("compose-title").textContent = title;
  document.getElementById("compose-to").value = to;
  document.getElementById("compose-cc").value = cc;
  document.getElementById("compose-subject").value = subject;
  document.getElementById("compose-body").value = body;
  document.getElementById("modal-compose").classList.remove("hidden");
  document.getElementById(to ? "compose-body" : "compose-to").focus();
}

async function openMetrics() {
  document.getElementById("modal-metrics").classList.remove("hidden");
  await loadMetrics();
}

async function loadMetrics() {
  const report = await rpc("get_metrics", {
    window_days: state.metricsDays,
    bucket_minutes: state.metricsBucket,
    operation_filter: state.metricsOp || null,
  });

  const opSelect = document.getElementById("metrics-op-filter");
  const prev = state.metricsOp;
  opSelect.innerHTML = `<option value="">All Operations</option>` +
    report.available_operations.map((o) => `<option value="${esc(o)}">${esc(o)}</option>`).join("");
  opSelect.value = prev;

  const truncNote = report.coverage_truncated ? " (capped by max_files_scanned)" : "";
  document.getElementById("metrics-meta").textContent =
    `Freshness: ${new Date(report.generated_at).toLocaleString()} | TZ: ${report.timezone} | Daily files: ${report.files_scanned}/${report.files_available}${truncNote} | Diagnostics: ${report.diagnostic_lines} | Malformed lines: ${report.malformed_lines}`;

  const errStr = report.error_rate_pct === null ? "Unavailable" : `${report.error_rate_pct.toFixed(2)}%`;
  const p50Str = report.latency.p50_ms === null ? "Unavailable" : `${report.latency.p50_ms.toFixed(1)} ms`;
  const p95Str = report.latency.p95_ms === null ? "N/A" : `${report.latency.p95_ms.toFixed(1)} ms`;
  const qpsStr = report.qps === null ? "Unavailable" : `${report.qps.toFixed(4)} /s`;

  document.getElementById("metrics-kpis").innerHTML = `
    <div class="kpi-card">
      <div class="kpi-label">Operations</div>
      <div class="kpi-value">${report.total_operations}</div>
      <div class="kpi-sub">${report.succeeded_operations} OK · ${report.failed_operations} Err</div>
    </div>
    <div class="kpi-card">
      <div class="kpi-label">Error Rate</div>
      <div class="kpi-value">${errStr}</div>
      <div class="kpi-sub">Failed / Total ops</div>
    </div>
    <div class="kpi-card">
      <div class="kpi-label">Latency p50</div>
      <div class="kpi-value">${p50Str}</div>
      <div class="kpi-sub">p95: ${p95Str}</div>
    </div>
    <div class="kpi-card">
      <div class="kpi-label">Throughput</div>
      <div class="kpi-value">${qpsStr}</div>
      <div class="kpi-sub">${report.total_work_items} mail items</div>
    </div>`;

  renderVolumeChart(report.buckets);
  renderLatencyChart(report.buckets);
  renderOpsTable(report.by_operation);
  renderFailures(report.recent_failures);
}

function renderVolumeChart(buckets) {
  const wrap = document.getElementById("chart-volume");
  if (!buckets || buckets.length === 0) {
    wrap.innerHTML = `<div class="list-empty" style="padding:20px">No time buckets in range</div>`;
    return;
  }
  const w = 780, h = 150, padL = 36, padR = 12, padT = 12, padB = 26;
  const maxVal = Math.max(1, ...buckets.map((b) => b.total));
  const plotW = w - padL - padR;
  const plotH = h - padT - padB;
  const step = plotW / buckets.length;
  const barW = Math.max(2, Math.min(18, step * 0.72));

  let bars = "";
  let labels = "";
  const labelStride = Math.max(1, Math.ceil(buckets.length / 6));
  buckets.forEach((b, i) => {
    const x = padL + i * step + (step - barW) / 2;
    const totalH = (b.total / maxVal) * plotH;
    const okH = (b.succeeded / maxVal) * plotH;
    const errH = (b.failed / maxVal) * plotH;
    if (okH > 0) {
      bars += `<rect x="${x.toFixed(1)}" y="${(padT + plotH - okH).toFixed(1)}" width="${barW.toFixed(1)}" height="${okH.toFixed(1)}" rx="2" fill="var(--accent)"><title>${esc(b.label)}: ${b.succeeded} OK, ${b.failed} Err</title></rect>`;
    }
    if (errH > 0) {
      bars += `<rect x="${x.toFixed(1)}" y="${(padT + plotH - totalH).toFixed(1)}" width="${barW.toFixed(1)}" height="${errH.toFixed(1)}" rx="2" fill="var(--red)"><title>${esc(b.label)}: ${b.failed} Err</title></rect>`;
    }
    if (i % labelStride === 0 || i === buckets.length - 1) {
      labels += `<text x="${(x + barW / 2).toFixed(1)}" y="${h - 6}" text-anchor="middle" font-size="10" fill="var(--text-tertiary)">${esc(b.label)}</text>`;
    }
  });

  wrap.innerHTML = `<svg viewBox="0 0 ${w} ${h}" width="100%" height="${h}">
    <line x1="${padL}" y1="${padT + plotH}" x2="${w - padR}" y2="${padT + plotH}" stroke="var(--separator)" />
    <text x="${padL - 6}" y="${padT + 8}" text-anchor="end" font-size="10" fill="var(--text-tertiary)">${maxVal}</text>
    <text x="${padL - 6}" y="${padT + plotH}" text-anchor="end" font-size="10" fill="var(--text-tertiary)">0</text>
    ${bars}${labels}
  </svg>`;
}

function renderLatencyChart(buckets) {
  const wrap = document.getElementById("chart-latency");
  const pts = (buckets || []).map((b, i) => ({ i, b })).filter((p) => p.b.p50_ms !== null);
  if (pts.length === 0) {
    wrap.innerHTML = `<div class="list-empty" style="padding:20px">Latency unavailable (no completed operations)</div>`;
    return;
  }
  const w = 780, h = 150, padL = 44, padR = 12, padT = 12, padB = 26;
  const maxMs = Math.max(10, ...pts.map((p) => p.b.p95_ms ?? p.b.p50_ms ?? 0));
  const plotW = w - padL - padR;
  const plotH = h - padT - padB;
  const denom = Math.max(1, buckets.length - 1);

  const toXY = (idx, val) => {
    const x = padL + (idx / denom) * plotW;
    const y = padT + plotH - (val / maxMs) * plotH;
    return `${x.toFixed(1)},${y.toFixed(1)}`;
  };

  const p50Points = pts.map((p) => toXY(p.i, p.b.p50_ms)).join(" ");
  const p95Points = pts.map((p) => toXY(p.i, p.b.p95_ms ?? p.b.p50_ms)).join(" ");

  wrap.innerHTML = `<svg viewBox="0 0 ${w} ${h}" width="100%" height="${h}">
    <line x1="${padL}" y1="${padT + plotH}" x2="${w - padR}" y2="${padT + plotH}" stroke="var(--separator)" />
    <text x="${padL - 6}" y="${padT + 8}" text-anchor="end" font-size="10" fill="var(--text-tertiary)">${Math.round(maxMs)}ms</text>
    <text x="${padL - 6}" y="${padT + plotH}" text-anchor="end" font-size="10" fill="var(--text-tertiary)">0</text>
    <polyline fill="none" stroke="var(--orange)" stroke-width="2" points="${p95Points}" />
    <polyline fill="none" stroke="var(--accent)" stroke-width="2.4" points="${p50Points}" />
    <text x="${w - padR}" y="${padT + 10}" text-anchor="end" font-size="10" fill="var(--accent)">p50</text>
    <text x="${w - padR - 28}" y="${padT + 10}" text-anchor="end" font-size="10" fill="var(--orange)">p95</text>
  </svg>`;
}

function renderOpsTable(ops) {
  const wrap = document.getElementById("metrics-ops-table");
  if (!ops || ops.length === 0) {
    wrap.innerHTML = `<div class="list-empty" style="padding:14px">No operations recorded</div>`;
    return;
  }
  wrap.innerHTML = `<table class="ops-table">
    <thead><tr><th>Operation</th><th>Total</th><th>Err Rate</th><th>p50</th><th>p95</th><th>Items</th></tr></thead>
    <tbody>
      ${ops.map((o) => `<tr>
        <td><code>${esc(o.operation)}</code></td>
        <td>${o.total}</td>
        <td>${o.error_rate_pct === null ? "N/A" : o.error_rate_pct.toFixed(1) + "%"}</td>
        <td>${o.latency.p50_ms === null ? "N/A" : o.latency.p50_ms.toFixed(1) + " ms"}</td>
        <td>${o.latency.p95_ms === null ? "N/A" : o.latency.p95_ms.toFixed(1) + " ms"}</td>
        <td>${o.work_items}</td>
      </tr>`).join("")}
    </tbody>
  </table>`;
}

function renderFailures(failures) {
  const wrap = document.getElementById("metrics-failures");
  if (!failures || failures.length === 0) {
    wrap.innerHTML = `<div class="list-empty" style="padding:14px">No failures in selected window</div>`;
    return;
  }
  wrap.innerHTML = failures
    .map((f) => `<div class="failure-item">
      <strong>${esc(f.operation)}</strong> · <span>${esc(new Date(f.ts).toLocaleString())}</span>
      <div style="color:var(--red);margin-top:2px">${esc(f.error || "Unknown error")}</div>
    </div>`)
    .join("");
}

function closeAllModals() {
  document.querySelectorAll(".modal-backdrop").forEach((m) => m.classList.add("hidden"));
}

function wireEvents() {
  const sidebar = document.getElementById("mailboxes-sidebar");
  const sidebarToggle = document.getElementById("btn-toggle-sidebar");
  sidebarToggle.addEventListener("click", () => {
    const open = sidebar.hidden;
    if (!open && sidebar.contains(document.activeElement)) sidebarToggle.focus();
    sidebar.hidden = !open;
    document.getElementById("app").classList.toggle("sidebar-hidden", !open);
    sidebarToggle.setAttribute("aria-expanded", String(open));
  });

  document.getElementById("btn-theme").addEventListener("click", () => {
    applyTheme({ ...state.theme, is_dark: !state.theme.is_dark });
  });

  document.getElementById("btn-sync").addEventListener("click", async () => {
    document.getElementById("sync-icon").classList.add("spinning");
    document.getElementById("sync-status").textContent = "Syncing accounts...";
    await rpc("sync_all");
  });

  document.getElementById("btn-compose").addEventListener("click", () => openCompose("new"));
  document.getElementById("btn-reply").addEventListener("click", () => openCompose("reply"));
  document.getElementById("btn-reply-all").addEventListener("click", () => openCompose("reply_all"));
  document.getElementById("btn-forward").addEventListener("click", () => openCompose("forward"));

  document.getElementById("btn-toggle-read").addEventListener("click", async () => {
    if (!state.selectedDetail) return;
    const next = !state.selectedDetail.summary.is_read;
    await rpc("set_read", { id: state.selectedDetail.summary.id, is_read: next });
    state.selectedDetail.summary.is_read = next;
    await refreshAll();
  });

  document.getElementById("btn-toggle-flag").addEventListener("click", async () => {
    if (!state.selectedDetail) return;
    const next = !state.selectedDetail.summary.is_flagged;
    await rpc("set_flagged", { id: state.selectedDetail.summary.id, is_flagged: next });
    state.selectedDetail.summary.is_flagged = next;
    await refreshAll();
  });

  document.getElementById("btn-archive").addEventListener("click", async () => {
    if (!state.selectedDetail) return;
    await rpc("move_message", { id: state.selectedDetail.summary.id, target_role: "archive" });
    state.selectedId = null;
    state.selectedDetail = null;
    showToast("Archived");
    await refreshAll();
  });

  document.getElementById("btn-trash").addEventListener("click", async () => {
    if (!state.selectedDetail) return;
    await rpc("move_message", { id: state.selectedDetail.summary.id, target_role: "trash" });
    state.selectedId = null;
    state.selectedDetail = null;
    showToast("Moved to Trash");
    await refreshAll();
  });

  const filterButtons = [...document.querySelectorAll("[data-filter]")];
  const activateFilter = (filter) => {
    state.filter = filter;
    renderMessageFilter();
    renderSidebar();
    loadMessages();
  };

  const onSidebarClick = (e) => {
    const toggle = e.target.closest("[data-toggle-account]");
    if (toggle) {
      const accountId = toggle.dataset.toggleAccount;
      const collapsed = !state.collapsedAccounts.has(accountId);
      if (collapsed) {
        state.collapsedAccounts.add(accountId);
      } else {
        state.collapsedAccounts.delete(accountId);
      }
      toggle.setAttribute("aria-expanded", String(!collapsed));
      document.getElementById(toggle.getAttribute("aria-controls")).hidden = collapsed;
      return;
    }

    const mbBtn = e.target.closest(".mb-row");
    if (mbBtn) {
      state.scope = mbBtn.dataset.scope ?? "all_inboxes";
      if (mbBtn.dataset.title) {
        document.getElementById("mailbox-title").textContent = mbBtn.dataset.title;
      }
      activateFilter(mbBtn.dataset.smartFilter ?? "all");
    }
  };
  document.getElementById("smart-mailboxes").addEventListener("click", onSidebarClick);
  document.getElementById("accounts-container").addEventListener("click", onSidebarClick);

  document.getElementById("message-list").addEventListener("click", (e) => {
    const row = e.target.closest(".msg-row");
    if (row) selectMessage(row.dataset.msgId);
  });

  document.getElementById("search-input").addEventListener("input", (e) => {
    state.search = e.target.value;
    clearTimeout(searchTimer);
    searchTimer = setTimeout(() => {
      loadMessages();
    }, 150);
  });

  filterButtons.forEach((btn) => {
    btn.addEventListener("click", () => activateFilter(btn.dataset.filter));
  });

  // Compose modal
  const composeModal = document.getElementById("modal-compose");
  const sendButton = document.getElementById("compose-send");
  composeModal.addEventListener("keydown", (e) => {
    if (e.key !== "Enter" || !e.ctrlKey || e.altKey || e.metaKey || e.shiftKey || e.isComposing) return;
    e.preventDefault();
    if (!e.repeat) sendButton.click();
  });
  document.getElementById("compose-cancel").addEventListener("click", closeAllModals);
  sendButton.addEventListener("click", async () => {
    sendButton.disabled = true;
    try {
      await rpc("send_email", {
        account_id: document.getElementById("compose-account").value,
        to: document.getElementById("compose-to").value,
        cc: document.getElementById("compose-cc").value,
        subject: document.getElementById("compose-subject").value,
        body: document.getElementById("compose-body").value,
        in_reply_to: state.composeReplyTo,
      });
      closeAllModals();
      showToast("Message sent");
      await refreshAll();
    } catch (err) {
      showToast(err.message);
    } finally {
      sendButton.disabled = false;
    }
  });

  // Account settings
  const settings = document.getElementById("modal-settings");
  const accountForm = document.getElementById("settings-add-account");
  const saveAccountButton = document.getElementById("account-save");
  document.getElementById("btn-settings").addEventListener("click", () => {
    renderAccountSettings();
    document.getElementById("settings-feedback").textContent = "";
    settings.showModal();
  });
  document.getElementById("settings-close").addEventListener("click", () => settings.close());
  document.getElementById("settings-account-list").addEventListener("click", (e) => {
    const button = e.target.closest("[data-del-account]");
    if (!button) return;
    const account = state.accounts.find((item) => item.id === button.dataset.delAccount);
    if (account) removeAccount(account);
  });
  document.getElementById("btn-add-account").addEventListener("click", () => {
    document.getElementById("account-feedback").textContent = "";
    showAccountSettingsView(true);
  });
  document.getElementById("account-cancel").addEventListener("click", () => showAccountSettingsView(false));
  settings.addEventListener("cancel", (e) => {
    if (!accountForm.classList.contains("hidden")) {
      e.preventDefault();
      if (!saveAccountButton.disabled) showAccountSettingsView(false);
    }
  });

  document.querySelectorAll("[data-preset]").forEach((chip) => {
    chip.addEventListener("click", () => {
      document.querySelectorAll("[data-preset]").forEach((c) => c.classList.remove("active"));
      chip.classList.add("active");
      const p = PRESETS[chip.dataset.preset];
      if (!p) return;
      document.getElementById("acc-imap-host").value = p.imap_host;
      document.getElementById("acc-imap-port").value = p.imap_port;
      document.getElementById("acc-imap-tls").value = p.imap_tls;
      document.getElementById("acc-smtp-host").value = p.smtp_host;
      document.getElementById("acc-smtp-port").value = p.smtp_port;
      document.getElementById("acc-smtp-tls").value = p.smtp_tls;
    });
  });

  document.getElementById("account-test").addEventListener("click", async () => {
    const fb = document.getElementById("account-feedback");
    fb.textContent = "Testing IMAP connection...";
    try {
      const msg = await rpc("test_account", {
        imap_host: document.getElementById("acc-imap-host").value,
        imap_port: Number(document.getElementById("acc-imap-port").value),
        imap_tls: document.getElementById("acc-imap-tls").value === "true",
        username: document.getElementById("acc-user").value || document.getElementById("acc-email").value,
        password: document.getElementById("acc-pass").value,
      });
      fb.textContent = msg;
      fb.style.color = "var(--green)";
    } catch (err) {
      fb.textContent = err.message;
      fb.style.color = "var(--red)";
    }
  });

  accountForm.addEventListener("submit", async (e) => {
    e.preventDefault();
    if (saveAccountButton.disabled) return;
    const cancelButton = document.getElementById("account-cancel");
    const fb = document.getElementById("account-feedback");
    saveAccountButton.disabled = true;
    cancelButton.disabled = true;
    fb.style.color = "";
    fb.textContent = "Saving account...";
    try {
      const email = document.getElementById("acc-email").value.trim();
      await rpc("save_account", {
        label: document.getElementById("acc-label").value.trim() || email,
        display_name: document.getElementById("acc-name").value.trim() || email,
        email,
        username: document.getElementById("acc-user").value.trim() || email,
        password: document.getElementById("acc-pass").value,
        imap_host: document.getElementById("acc-imap-host").value.trim(),
        imap_port: Number(document.getElementById("acc-imap-port").value),
        imap_tls: document.getElementById("acc-imap-tls").value === "true",
        smtp_host: document.getElementById("acc-smtp-host").value.trim(),
        smtp_port: Number(document.getElementById("acc-smtp-port").value),
        smtp_tls: document.getElementById("acc-smtp-tls").value,
      });
    } catch (err) {
      fb.textContent = err.message;
      fb.style.color = "var(--red)";
      return;
    } finally {
      saveAccountButton.disabled = false;
      cancelButton.disabled = false;
    }
    accountForm.reset();
    accountForm.querySelector('[data-preset="custom"]').click();
    showAccountSettingsView(false);
    const feedback = document.getElementById("settings-feedback");
    feedback.textContent = "Account saved.";
    try {
      await refreshAll();
      renderAccountSettings();
    } catch (err) {
      feedback.textContent = `Account saved. Refresh failed: ${err.message}`;
    }
  });

  // Metrics & shortcuts modals
  document.getElementById("btn-open-metrics").addEventListener("click", openMetrics);
  document.getElementById("metrics-close").addEventListener("click", closeAllModals);
  document.getElementById("metrics-refresh").addEventListener("click", loadMetrics);
  document.querySelectorAll("#metrics-range-group .seg-btn").forEach((btn) => {
    btn.addEventListener("click", () => {
      document.querySelectorAll("#metrics-range-group .seg-btn").forEach((b) => b.classList.remove("active"));
      btn.classList.add("active");
      state.metricsDays = Number(btn.dataset.days);
      loadMetrics();
    });
  });
  document.getElementById("metrics-bucket").addEventListener("change", (e) => {
    state.metricsBucket = Number(e.target.value);
    loadMetrics();
  });
  document.getElementById("metrics-op-filter").addEventListener("change", (e) => {
    state.metricsOp = e.target.value;
    loadMetrics();
  });

  document.getElementById("btn-shortcuts").addEventListener("click", () => {
    document.getElementById("modal-shortcuts").classList.remove("hidden");
  });
  document.getElementById("shortcuts-close").addEventListener("click", closeAllModals);

  // Keyboard shortcuts
  document.addEventListener("keydown", (e) => {
    if (settings.open) return;
    const toggleMailboxes = e.metaKey ? e.key.toLowerCase() === "e" : e.key === "F8";
    if (toggleMailboxes && !e.ctrlKey && !e.altKey && !e.shiftKey) {
      e.preventDefault();
      if (!e.repeat) sidebarToggle.click();
      return;
    }
    const tag = document.activeElement?.tagName;
    const typing = tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT";
    if (e.key === "Escape") {
      closeAllModals();
      if (typing) document.activeElement.blur();
      return;
    }
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "r") {
      e.preventDefault();
      document.getElementById("btn-sync").click();
      return;
    }
    if (typing || e.ctrlKey || e.metaKey || e.altKey) return;

    if (e.key === "?") {
      document.getElementById("modal-shortcuts").classList.remove("hidden");
    } else if (e.key === "c") {
      openCompose("new");
    } else if (e.key === "r") {
      openCompose("reply");
    } else if (e.key === "a") {
      openCompose("reply_all");
    } else if (e.key === "f") {
      document.getElementById("btn-toggle-flag").click();
    } else if (e.key === "u") {
      document.getElementById("btn-toggle-read").click();
    } else if (e.key === "e") {
      document.getElementById("btn-archive").click();
    } else if (e.key === "Delete" || e.key === "Backspace") {
      document.getElementById("btn-trash").click();
    } else if (e.key === "[" || e.key === "]") {
      e.preventDefault();
      const index = filterButtons.findIndex((btn) => btn.dataset.filter === state.filter);
      const step = e.key === "[" ? -1 : 1;
      const next = filterButtons[(index + step + filterButtons.length) % filterButtons.length];
      next.focus();
      next.click();
    } else if (e.key === "/") {
      e.preventDefault();
      document.getElementById("search-input").focus();
    } else if (e.key === "m") {
      openMetrics();
    } else if (e.key === "q") {
      rpc("quit_app");
    } else if (e.key === "j" || e.key === "k") {
      if (state.messages.length === 0) return;
      const idx = state.messages.findIndex((m) => m.id === state.selectedId);
      const nextIdx = e.key === "j"
        ? Math.min(state.messages.length - 1, idx + 1)
        : Math.max(0, idx <= 0 ? 0 : idx - 1);
      selectMessage(state.messages[nextIdx].id);
    }
  });
}

async function init() {
  wireEvents();
  const boot = await rpc("bootstrap");
  applyTheme(boot.theme);
  state.accounts = boot.accounts;
  state.mailboxes = boot.mailboxes;
  state.counts = boot.counts;
  renderSidebar();
  await loadMessages();
  if (state.messages.length > 0) {
    await selectMessage(state.messages[0].id);
  }
}

init().catch((err) => {
  console.error(err);
  showToast(`Startup error: ${err.message}`);
});
