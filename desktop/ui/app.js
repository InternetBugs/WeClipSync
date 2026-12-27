const el = id => document.getElementById(id);
const send = (action, fields = {}) => window.ipc.postMessage(JSON.stringify({ action, ...fields }));
const SVG_NS = "http://www.w3.org/2000/svg";

let view;
let entering = false;
let adding = false;
let busy = false;
let activeTab = "home";
let lastPeers;
let lastCode = "";
let hadSelection = false;
let saveTimer;

function amount(bytes) {
  if (bytes < 1024) return bytes + " B";
  if (bytes < 1024 ** 2) return (bytes / 1024).toFixed(1) + " KiB";
  return (bytes / 1024 ** 2).toFixed(1) + " MiB";
}

function svgEl(tag, attrs = {}) {
  const node = document.createElementNS(SVG_NS, tag);
  for (const [k, v] of Object.entries(attrs)) node.setAttribute(k, v);
  return node;
}

function deviceIcon(name) {
  const lower = (name || "").toLowerCase();
  const svg = svgEl("svg", {
    viewBox: "0 0 20 20",
    width: "16",
    height: "16",
    fill: "none",
    "aria-hidden": "true",
  });
  if (/iphone|ipad|ios|android|pixel|xiaomi|huawei|oppo|vivo|samsung|oneplus|redmi|phone/.test(lower)) {
    svg.append(
      svgEl("rect", { x: "5.5", y: "2.5", width: "9", height: "15", rx: "2", stroke: "currentColor", "stroke-width": "1.5" }),
      svgEl("path", { d: "M8.8 14.8H11.2", stroke: "currentColor", "stroke-width": "1.5", "stroke-linecap": "round" })
    );
  } else if (/mac|macbook|imac|darwin/.test(lower)) {
    svg.append(
      svgEl("rect", { x: "3.2", y: "4", width: "13.6", height: "9.4", rx: "1.6", stroke: "currentColor", "stroke-width": "1.5" }),
      svgEl("path", { d: "M1.8 15.4H18.2", stroke: "currentColor", "stroke-width": "1.6", "stroke-linecap": "round" })
    );
  } else {
    svg.append(
      svgEl("rect", { x: "2.6", y: "3.5", width: "14.8", height: "10", rx: "1.8", stroke: "currentColor", "stroke-width": "1.5" }),
      svgEl("path", { d: "M7.5 16.5H12.5M10 13.5V16.5", stroke: "currentColor", "stroke-width": "1.5", "stroke-linecap": "round" })
    );
  }
  return svg;
}

function setTab(nextTab) {
  activeTab = nextTab;
  const home = activeTab === "home";
  el("homeView").hidden = !home;
  el("settingsView").hidden = home;
  el("tabHome").setAttribute("aria-selected", String(home));
  el("tabSettings").setAttribute("aria-selected", String(!home));
}

function drawOtpCells() {
  const value = el("digits").value;
  const cells = el("otpCells").children;
  const activeIndex = Math.min(value.length, cells.length - 1);
  for (let i = 0; i < cells.length; i++) {
    const ch = value[i] || "";
    cells[i].textContent = ch;
    cells[i].classList.toggle("filled", !!ch);
    cells[i].classList.toggle("active", i === activeIndex);
  }
}

function drawIssuedCode(code) {
  if (code === lastCode) return;
  lastCode = code;
  const container = el("code");
  container.replaceChildren(...Array.from(code).map(digit => {
    const cell = document.createElement("span");
    cell.textContent = digit;
    return cell;
  }));
  const bar = el("timerBar");
  bar.classList.remove("running");
  if (code) {
    void bar.offsetWidth;
    bar.classList.add("running");
  }
}

function drawPeers(peers, policy) {
  const key = JSON.stringify([peers, policy.trusted_senders, policy.copy_target]);
  if (key === lastPeers) return;
  lastPeers = key;
  const previous = el("destination").value;
  const labels = peers.map(({ name, id }) => {
    const duplicate = peers.some(peer => peer.id !== id && peer.name === name);
    return duplicate ? name + " · " + id.slice(-6) : name;
  });
  const options = () => peers.map(({ id }, index) => new Option(labels[index], id));
  el("destination").replaceChildren(...options());
  if (peers.some(peer => peer.id === previous)) el("destination").value = previous;
  el("copyTarget").replaceChildren(new Option("关闭", ""), ...options());
  if (peers.some(peer => peer.id === policy.copy_target)) el("copyTarget").value = policy.copy_target;
  el("peerCount").hidden = peers.length === 0;
  el("peerCount").textContent = String(peers.length);

  el("peers").replaceChildren(...peers.map(({ id }, index) => {
    const item = document.createElement("li");
    item.className = "row";

    const info = document.createElement("div");
    info.className = "peer-info";
    const iconWrap = document.createElement("span");
    iconWrap.className = "peer-icon";
    iconWrap.append(deviceIcon(labels[index]));
    const name = document.createElement("span");
    name.className = "peer-name";
    name.textContent = labels[index];
    name.title = labels[index];
    info.append(iconWrap, name);

    const label = document.createElement("label");
    label.textContent = "自动接收";
    const trust = document.createElement("input");
    trust.type = "checkbox";
    trust.setAttribute("role", "switch");
    trust.setAttribute("aria-label", "自动接收来自 " + labels[index] + " 的文件");
    trust.checked = policy.trusted_senders.includes(id);
    trust.onchange = () => send("trust", { peer: id, enabled: trust.checked });
    label.append(trust);
    item.append(info, label);
    return item;
  }));
}

function drawFiles() {
  const { status, selection, policy } = view;
  const { file, online, peers } = status;
  const { phase, peer, bytes, total, rate, name, copied } = file;
  const active = ["invited", "waiting", "connecting", "sending", "receiving"].includes(phase);
  const moving = phase === "sending" || phase === "receiving";
  const invited = phase === "invited";
  const titles = {
    invited: peer + " 想发送文件",
    waiting: "等待 " + peer + " 接收",
    connecting: "正在连接 " + peer,
    sending: "正在发送给 " + peer,
    receiving: "正在接收来自 " + peer + " 的文件",
    sent: "已发送给 " + peer,
    received: "已收到 " + peer + " 的文件",
    failed: "传输失败",
    cancelled: "已取消传输",
  };
  el("transfer").hidden = phase === "idle" || (!active && !!selection);
  el("transfer").dataset.phase = phase;
  el("discoveryError").hidden = !file.discovery_error;
  el("fileTitle").textContent = titles[phase] || "";
  el("stopFile").hidden = !active;
  el("stopFile").textContent = invited ? "忽略" : "取消";
  el("acceptFile").hidden = !invited;
  el("acceptFile").disabled = policy.paused;
  el("progress").hidden = !moving;
  if (total) el("progress").value = 100 * bytes / total;
  else el("progress").removeAttribute("value");

  const details = [];
  if (invited) details.push("确认后将保存到下载目录的 WeClipSync 文件夹");
  if (name) details.push(name);
  if (moving) {
    details.push(amount(bytes) + (total ? " / " + amount(total) : ""));
    if (rate) details.push(amount(rate) + "/s");
  } else if (total !== null) {
    details.push(amount(total));
  }
  if (phase === "received") details.push(copied ? "已复制到剪贴板，可直接粘贴" : "已保存到接收文件夹");
  if (file.message) details.push(file.message);
  el("fileDetail").textContent = details.join(" · ");

  el("selection").hidden = !selection || active;
  el("filename").textContent = selection ? selection.name : "";
  el("filename").title = selection ? selection.name : "";
  el("filesize").textContent = selection ? amount(selection.bytes) : "";
  el("pickFile").hidden = !!selection || active;
  el("pickFile").disabled = el("sendFile").disabled = !online || policy.paused || active;
  el("add").disabled = active;
  el("fileSettingsCard").hidden = peers.length === 0;
  drawPeers(peers, policy);
}

function draw() {
  if (!view) return;
  const { status, policy, device, autostart, notice } = view;
  const { peers, pairing, connecting, online, activity } = status;
  const paired = peers.length > 0;
  const idle = pairing.step === "idle";
  const paused = policy.paused;
  const disconnected = !online && !!status.error;
  const showPairing = !paired || adding || !idle;
  const message = notice || status.error;

  el("device").textContent = device;
  el("settingsDevice").textContent = device;
  el("pauseText").textContent = paused ? "恢复" : "暂停";
  el("pause").setAttribute("aria-label", paused ? "恢复同步" : "暂停同步");
  el("pauseIcon").toggleAttribute("hidden", paused);
  el("resumeIcon").toggleAttribute("hidden", !paused);
  el("pause").hidden = !paired && !paused;

  let state = "unpaired";
  if (connecting || pairing.step === "starting") state = "connecting";
  else if (disconnected) state = "error";
  else if (!idle) state = "pairing";
  else if (paused) state = "paused";
  else if (paired) state = "active";
  document.body.dataset.state = state;
  document.querySelector(".art b").textContent = paused ? "Ⅱ" : "⇄";

  let headline = "连接另一台设备";
  let summary = "配对后自动同步新复制的文字和图片。";
  if (connecting || pairing.step === "starting") {
    headline = "正在连接…";
    summary = "正在与微信输入法同步服务建立连接。";
  } else if (disconnected) {
    headline = "连接中断";
    summary = "稍后将自动重连。";
  } else if (!idle) {
    headline = pairing.step === "confirm" ? "核对设备" : "等待配对";
    summary = "请在两台设备上完成配对。";
  } else if (paused) {
    headline = "同步已暂停";
    summary = "恢复后只会发送新复制的内容。";
  } else if (paired) {
    headline = "自动同步已开启";
    summary = activity || "新复制的文字和图片将同步到已配对设备。";
  }
  el("headline").textContent = headline;
  el("summary").textContent = summary;

  el("error").hidden = !message;
  el("error").querySelector("span").textContent = message || "";
  el("retry").hidden = !status.error || !idle || connecting;

  el("devices").hidden = !paired || showPairing;
  drawFiles();
  document.body.classList.toggle("paired", !showPairing);

  el("pairing").hidden = !showPairing;
  el("choices").hidden = !idle || entering;
  el("issue").disabled = busy || connecting;
  el("issue").textContent = paired ? "生成配对码邀请设备" : "生成配对码";
  el("enter").hidden = paired;
  el("enter").disabled = busy || connecting;
  el("choices").style.gridTemplateColumns = paired ? "1fr" : "";
  el("entry").hidden = !idle || !entering;
  el("issued").hidden = pairing.step !== "issued";
  drawIssuedCode(pairing.step === "issued" ? (pairing.code || "") : "");
  el("confirm").hidden = pairing.step !== "confirm";
  el("peer").textContent = pairing.peer || "";
  el("approve").disabled = busy;
  el("waiting").hidden = !["joining", "starting"].includes(pairing.step);
  el("waitingText").textContent = pairing.step === "joining" ? "请在发码设备上确认。" : "正在请求配对…";
  el("cancel").hidden = idle && !entering && !adding;
  el("cancel").disabled = busy || connecting || pairing.step === "starting";
  el("hint").hidden = !idle || entering || paired;

  el("autostart").checked = autostart;
  const excludedCount = policy.excluded_apps.length;
  el("count").textContent = excludedCount ? excludedCount + " 个应用" : "未设置";
  el("settingsBadge").hidden = excludedCount === 0 && !policy.copy_target;
  el("appsLabel").textContent = device.endsWith("Mac")
    ? "按前台应用名或 Bundle ID 排除，用逗号隔开"
    : "按剪贴板来源的程序名排除，用逗号隔开";
  if (document.activeElement !== el("apps")) el("apps").value = policy.excluded_apps.join(", ");
  drawOtpCells();
  validate();
}

window.render = next => {
  const hasSelection = !!next.selection;
  const incoming = next.status.file.phase === "invited";
  const confirming = next.status.pairing.step === "confirm";
  if (incoming || confirming || (hasSelection && !hadSelection)) {
    setTab("home");
  }
  hadSelection = hasSelection;
  if (incoming) adding = false;
  if (next.status.pairing.step !== "idle" || next.status.error) {
    entering = false;
    el("digits").value = "";
  }
  if (next.status.pairing.step !== "idle") adding = false;
  view = next;
  busy = false;
  draw();
};

function validate() {
  el("join").disabled = busy || view?.status.connecting || !/^\d{6}$/.test(el("digits").value);
}

function submit(action, data) {
  if (busy) return;
  busy = true;
  draw();
  send(action, data);
}

el("tabHome").onclick = () => setTab("home");
el("tabSettings").onclick = () => setTab("settings");

el("digits").oninput = () => {
  el("digits").value = el("digits").value.replace(/\D/g, "").slice(0, 6);
  drawOtpCells();
  validate();
};
el("digits").onfocus = () => {
  el("otpWrap").classList.add("focused");
  drawOtpCells();
};
el("digits").onblur = () => {
  el("otpWrap").classList.remove("focused");
};
el("digits").onkeydown = event => {
  if (event.key === "Enter" && !el("join").disabled) el("join").click();
};

el("enter").onclick = () => {
  entering = true;
  draw();
  el("digits").focus();
};
el("issue").onclick = () => submit("issue");
el("join").onclick = () => {
  submit("join", { code: el("digits").value });
  el("digits").value = "";
  drawOtpCells();
  validate();
};
el("cancel").onclick = () => {
  entering = false;
  adding = false;
  el("digits").value = "";
  drawOtpCells();
  if (view.status.pairing.step !== "idle") submit("cancel");
  else draw();
};
el("approve").onclick = () => submit("confirm");
el("retry").onclick = () => submit("retry");
el("pause").onclick = () => send("pause");
el("add").onclick = () => {
  adding = true;
  setTab("home");
  draw();
};
el("pickFile").onclick = () => send("pickFile");
el("clearFile").onclick = () => send("clearFile");
el("sendFile").onclick = () => send("sendFile", { target: el("destination").value });
el("acceptFile").onclick = () => send("acceptFile", { token: view.status.file.token });
el("stopFile").onclick = () => send("cancelFile", { token: view.status.file.token });
el("downloads").onclick = () => send("openDownloads");
el("copyTarget").onchange = event => send("copyTarget", { peer: event.target.value || null });
el("autostart").onchange = event => send("autostart", { enabled: event.target.checked });
el("save").onclick = () => {
  send("exclude", { names: el("apps").value });
  el("exclusions").open = false;
  const btn = el("save");
  btn.textContent = "已保存";
  clearTimeout(saveTimer);
  saveTimer = setTimeout(() => { btn.textContent = "保存"; }, 1400);
};

send("ready");
