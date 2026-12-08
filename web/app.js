const byId = (id) => document.getElementById(id);
const list = byId("server-list");
const status = byId("status");
const catalogStatus = byId("catalog-status");
const play = byId("play");
const playModsSolo = byId("play-mods-solo");
const exit = byId("exit");
const installLauncher = byId("install-launcher");
const accountMode = byId("account-mode");
const offlineProfile = byId("offline-profile");
const nickname = byId("nickname");
const downloadProgress = byId("download-progress");
const progressBar = byId("progress-bar");
const progressHeading = byId("progress-heading");
const progressPercent = byId("progress-percent");
const progressDetail = byId("progress-detail");
const sizeFormat = new Intl.NumberFormat("pt-BR", { maximumFractionDigits: 1 });
const dateFormat = new Intl.DateTimeFormat("pt-BR", { day: "numeric", month: "short", year: "numeric" });
let preferredMode = "offline";
try {
  if (localStorage.getItem("totalconector.accountMode") === "microsoft") preferredMode = "microsoft";
  nickname.value = localStorage.getItem("totalconector.nickname") || "";
} catch {
  // The launch form works with browser storage disabled.
}
let catalog;
let selection;
let busy = false;
let closed = false;
let progressWatcher;

function showStatus(message, isError = false) {
  status.textContent = message;
  status.classList.toggle("error", isError);
}

function selectServer(server) {
  selection = server;
  const local = catalog.mode === "local";
  for (const button of list.children) {
    button.setAttribute("aria-pressed", String(button.dataset.id === server.id));
  }
  byId("cover").classList.toggle("totalcraft-v1", server.id === "totalcraft-v1");
  byId("server-name").textContent = server.name;
  const subtitle = byId("server-subtitle");
  subtitle.textContent = server.subtitle || "";
  subtitle.hidden = !server.subtitle;
  byId("description").textContent = server.description;
  byId("minecraft-version").textContent = server.minecraft_version || "";
  const featuredMods = byId("featured-mods");
  featuredMods.replaceChildren();
  for (const mod of server.featured_mods || []) {
    const item = document.createElement("li");
    item.textContent = mod;
    featuredMods.append(item);
  }
  featuredMods.hidden = !featuredMods.children.length;
  byId("pack-version").textContent = server.modpack?.branch
    ? `GitHub · ${server.modpack.branch}`
    : server.modpack?.version || "Aguardando publicação";
  byId("server-address").textContent = server.address || "A definir";
  byId("server").hidden = false;
  byId("download").hidden = local || !catalog.launcher_url;
  play.hidden = false;
  play.disabled = busy || closed || !server.modpack || !server.address;
  playModsSolo.hidden = false;
  playModsSolo.disabled = busy || closed || !server.modpack;
  byId("account").hidden = !server.allow_offline;
  accountMode.value = server.allow_offline ? preferredMode : "microsoft";
  updateAccount();
  loadUpdates(server);
}

async function loadUpdates(server) {
  const updates = byId("updates");
  const updatesNav = byId("updates-nav");
  const items = byId("updates-list");
  const note = byId("updates-status");
  items.replaceChildren();
  note.textContent = "";
  updates.hidden = updatesNav.hidden = !server.modpack?.repository;
  if (updates.hidden) return;

  const repo = `https://github.com/${server.modpack.repository}`;
  byId("updates-link").href = `${repo}/commits/${encodeURIComponent(server.modpack.branch)}`;
  note.textContent = "Consultando atualizações…";
  try {
    const response = await fetch(`/api/updates/${encodeURIComponent(server.id)}`);
    if (!response.ok) throw new Error();
    const commits = await response.json();
    if (selection !== server) return;
    for (const entry of commits) {
      const item = document.createElement("li");
      const link = document.createElement("a");
      link.className = "update-card";
      link.href = `${repo}/commit/${entry.sha}`;
      link.target = "_blank";
      link.rel = "noopener noreferrer";
      const title = document.createElement("strong");
      title.textContent = entry.title || "Atualização do modpack";
      link.append(title);
      if (entry.description) {
        const description = document.createElement("span");
        description.className = "update-description";
        description.textContent = entry.description;
        link.append(description);
      }
      const meta = document.createElement("span");
      meta.className = "update-meta";
      const time = document.createElement("time");
      time.dateTime = entry.date;
      time.textContent = dateFormat.format(new Date(entry.date));
      const revision = document.createElement("code");
      revision.textContent = entry.sha.slice(0, 7);
      meta.append(time, revision);
      link.append(meta);
      item.append(link);
      items.append(item);
    }
    note.textContent = commits.length ? "" : "O histórico ainda está vazio.";
  } catch {
    if (selection === server) note.textContent = "Histórico indisponível. Consulte o repositório no GitHub.";
  }
}

function updateAccount() {
  const mode = accountMode.value;
  const local = catalog.mode === "local";
  offlineProfile.hidden = mode !== "offline";
  nickname.disabled = offlineProfile.hidden || busy || closed;
  installLauncher.hidden = true;

  let hint;
  if (!selection.modpack || !selection.address) {
    hint = "O servidor estará disponível após a publicação do modpack e do endereço.";
  } else if (local) {
    hint = mode === "offline"
      ? "Informe seu nick. O launcher prepara o Freesm e o modpack automaticamente."
      : "No primeiro acesso, entre com sua conta Microsoft no Prism Launcher.";
  } else if (catalog.launcher_url) {
    hint = "Primeira vez? Baixe e abra o TotalConector no Windows. Depois, clique em Jogar aqui no site.";
  } else {
    hint = "O download do launcher para Windows ainda não foi publicado.";
  }
  byId("hint").textContent = hint;
  if (!busy && !closed) showStatus("");
}

async function request(path, payload) {
  const options = { method: "POST" };
  if (payload) {
    options.headers = { "Content-Type": "application/json" };
    options.body = JSON.stringify(payload);
  }
  const response = await fetch(path, options);
  const result = await response.json().catch(() => ({ message: "O launcher recusou a solicitação." }));
  return { ok: response.ok, statusCode: response.status, message: result.message };
}

function setBusy(value) {
  busy = value;
  play.disabled = busy || closed || !selection.modpack || !selection.address;
  playModsSolo.disabled = busy || closed || !selection.modpack;
  exit.disabled = busy || closed;
  accountMode.disabled = busy || closed;
  nickname.disabled = offlineProfile.hidden || busy || closed;
  for (const button of list.children) button.disabled = busy;
}

accountMode.addEventListener("change", () => {
  preferredMode = accountMode.value;
  try { localStorage.setItem("totalconector.accountMode", preferredMode); } catch {}
  updateAccount();
});
nickname.addEventListener("keydown", (event) => {
  if (event.key === "Enter" && !play.disabled) play.click();
});

function showProgress(progress) {
  const phases = {
    launcher_download: "Baixando o Freesm Launcher…",
    launcher_install: "Instalando o Freesm Launcher…",
    java_download: "Baixando o Java 8…",
    java_install: "Preparando o Java 8…",
    game_prepare: "Preparando o Minecraft 1.5.2…",
    game_download: "Baixando arquivos do Minecraft…",
    check: "Consultando o GitHub…",
    download: "Baixando arquivos do modpack…",
    install: "Aplicando a atualização…",
    launch: "Abrindo o launcher do Minecraft…",
  };
  const downloading = ["download", "launcher_download", "java_download", "game_download"].includes(progress.stage);
  const percent = downloading && progress.total > 0
    ? Math.min(progress.finished_files === progress.total_files ? 100 : 99, Math.floor(progress.received * 100 / progress.total))
    : null;
  progressHeading.textContent = phases[progress.stage] || "Preparando o modpack…";
  progressPercent.textContent = percent === null ? "" : `${percent}%`;
  if (percent === null) progressBar.removeAttribute("value");
  else progressBar.value = percent;

  if (downloading) {
    const mib = (bytes) => sizeFormat.format(bytes / 1048576);
    const size = progress.total ? `${mib(progress.received)} de ${mib(progress.total)} MiB` : `${mib(progress.received)} MiB`;
    const file = progress.file ? ` · ${progress.file}` : "";
    progressDetail.textContent = `${size} · ${progress.finished_files}/${progress.total_files} arquivos${file}`;
  } else {
    progressDetail.textContent = "";
  }
}

function followProgress(ticket) {
  progressWatcher?.abort();
  progressWatcher = new AbortController();
  watchProgress(progressWatcher.signal, ticket);
}

function clearWebsiteTicket() {
  try { sessionStorage.removeItem("totalconector.websiteTicket"); } catch {}
}

async function watchProgress(signal, ticket, retries = 0) {
  if (signal.aborted) return;
  try {
    const path = ticket ? "/api/website-progress" : "/api/progress";
    const headers = ticket ? { Authorization: `Bearer ${ticket.token}` } : {};
    const response = await fetch(path, { signal, headers });
    if (ticket && response.status === 404) {
      if (Date.now() - ticket.started < 45000) {
        setBusy(true);
        setTimeout(() => watchProgress(signal, ticket), 900);
      } else {
        clearWebsiteTicket();
        downloadProgress.hidden = true;
        showStatus("O TotalConector não respondeu. Abra o executável atualizado uma vez e tente de novo.", true);
        setBusy(false);
      }
      return;
    }
    if (!response.ok) throw new Error();
    const progress = await response.json();
    if (signal.aborted) return;
    const terminal = {
      ready: "Iniciando o Minecraft no Windows.",
      ready_singleplayer: "Iniciando o Minecraft no Windows. Escolha Singleplayer no menu do jogo.",
      error: "O TotalConector encontrou um erro ao preparar o jogo. Tente novamente.",
      prism_required: "Instale o Prism Launcher para jogar com a conta Microsoft.",
      profile_busy: "Feche a sessão anterior do Minecraft para iniciar outra.",
      pack_unavailable: "O GitHub recusou a consulta do modpack. Tente novamente mais tarde.",
    };
    if (!progress.stage || Object.hasOwn(terminal, progress.stage)) {
      if (progress.stage === "prism_required") {
        installLauncher.href = "https://prismlauncher.org/download/";
        installLauncher.textContent = "Instalar Prism Launcher";
        installLauncher.hidden = false;
      }
      if (ticket) clearWebsiteTicket();
      const message = progress.message || terminal[progress.stage];
      if (message) showStatus(message, !progress.stage.startsWith("ready"));
      downloadProgress.hidden = true;
      setBusy(false);
      return;
    }
    if (ticket) showStatus("");
    setBusy(true);
    downloadProgress.hidden = false;
    showProgress(progress);
    setTimeout(() => watchProgress(signal, ticket), ticket ? 1100 : 400);
  } catch {
    if (signal.aborted) return;
    if (retries < 5) {
      setTimeout(() => watchProgress(signal, ticket, retries + 1), 600);
      return;
    }
    showStatus("Não foi possível acompanhar o launcher. Recarregue esta página para consultar o progresso.", true);
    downloadProgress.hidden = true;
    setBusy(false);
  }
}

async function playModpack(singleplayer) {
  const mode = accountMode.value;
  const payload = { mode, singleplayer };
  if (mode === "offline") {
    nickname.value = nickname.value.trim();
    if (!nickname.reportValidity()) return;
    payload.nickname = nickname.value;
    try { localStorage.setItem("totalconector.nickname", nickname.value); } catch {}
  }
  progressWatcher?.abort();
  setBusy(true);
  installLauncher.hidden = true;
  showStatus("");
  if (catalog.mode === "web") {
    try {
      const random = crypto.getRandomValues(new Uint8Array(32));
      const token = Array.from(random, (byte) => byte.toString(16).padStart(2, "0")).join("");
      const ticket = { token, started: Date.now() };
      try { sessionStorage.setItem("totalconector.websiteTicket", JSON.stringify(ticket)); } catch {}
      const query = new URLSearchParams({
        ticket: token, server: selection.id, mode, singleplayer: String(singleplayer), site: location.origin,
      });
      if (payload.nickname) query.set("nickname", payload.nickname);
      const link = byId("open-app");
      link.href = `totalconector://play/v1?${query}`;
      showStatus("Confirme a abertura do TotalConector se o navegador pedir.");
      const reserve = fetch("/api/website-progress", {
        method: "POST", headers: { Authorization: `Bearer ${token}` }, keepalive: true,
      });
      link.click();
      followProgress(ticket);
      if (!(await reserve).ok) throw new Error("O site recusou o pedido");
    } catch {
      progressWatcher?.abort();
      clearWebsiteTicket();
      downloadProgress.hidden = true;
      showStatus("Não foi possível abrir o TotalConector. Confira se o executável atualizado já foi aberto neste PC.", true);
      setBusy(false);
    }
    return;
  }
  showProgress({ stage: "check" });
  downloadProgress.hidden = false;
  try {
    const result = await request(`/api/play/${encodeURIComponent(selection.id)}`, payload);
    if (result.statusCode === 202) {
      followProgress();
      return;
    }
    installLauncher.href = "https://prismlauncher.org/download/";
    installLauncher.textContent = "Instalar Prism Launcher";
    installLauncher.hidden = result.statusCode !== 412;
    showStatus(result.message, !result.ok);
  } catch {
    showStatus("Conexão com o launcher interrompida. Abra o executável novamente.", true);
  }
  downloadProgress.hidden = true;
  setBusy(false);
}

play.addEventListener("click", () => playModpack(false));
playModsSolo.addEventListener("click", () => playModpack(true));

exit.addEventListener("click", async () => {
  setBusy(true);
  try {
    const result = await request("/api/exit");
    closed = result.ok;
    showStatus(result.message, !result.ok);
  } catch {
    showStatus("A conexão com o launcher foi encerrada.");
    closed = true;
  } finally {
    setBusy(false);
  }
});

async function load() {
  try {
    const response = await fetch("/api/catalog");
    if (!response.ok) throw new Error();
    catalog = await response.json();
    exit.hidden = catalog.mode !== "local";
    if (catalog.mode === "web" && catalog.launcher_url) {
      byId("download").href = catalog.launcher_url;
    }

    for (const server of catalog.servers) {
      const button = document.createElement("button");
      button.type = "button";
      button.className = "server-option";
      button.dataset.id = server.id;
      const symbol = document.createElement("span");
      symbol.className = "server-thumb";
      symbol.classList.toggle("totalcraft-v1", server.id === "totalcraft-v1");
      symbol.setAttribute("aria-hidden", "true");
      symbol.textContent = server.name.slice(0, 2).toUpperCase();
      const label = document.createElement("span");
      label.className = "server-label";
      label.textContent = server.name;
      if (server.minecraft_version) {
        const version = document.createElement("span");
        version.className = "server-version";
        version.textContent = `Minecraft ${server.minecraft_version}`;
        label.append(version);
      }
      button.append(symbol, label);
      button.addEventListener("click", () => selectServer(server));
      list.append(button);
    }
    selectServer(catalog.servers[0]);
    catalogStatus.hidden = true;
    if (catalog.mode === "local") {
      followProgress();
    } else {
      try {
        const ticket = JSON.parse(sessionStorage.getItem("totalconector.websiteTicket"));
        if (ticket && /^[a-f0-9]{64}$/.test(ticket.token) && Number.isFinite(ticket.started)) {
          setBusy(true);
          followProgress(ticket);
        }
      } catch {}
    }
  } catch {
    catalogStatus.textContent = "Não foi possível carregar o catálogo. Recarregue a página para tentar novamente.";
    catalogStatus.classList.add("error");
  }
}

load();
