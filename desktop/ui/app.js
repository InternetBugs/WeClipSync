const el = id => document.getElementById(id);
const send = (action, fields = {}) => window.ipc.postMessage(JSON.stringify({ action, ...fields }));
let view;
let entering = false;
let adding = false;
let busy = false;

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
  el("pause").textContent = paused ? "恢复同步" : "暂停同步";
  el("pause").hidden = !paired && !paused;
  document.body.dataset.state = paused ? "paused" : "active";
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
  el("peers").replaceChildren(...peers.map(({ name }) => {
    const item = document.createElement("li");
    item.textContent = name;
    return item;
  }));
  el("pairing").hidden = !showPairing;
  el("choices").hidden = !idle || entering;
  el("issue").disabled = busy || connecting;
  el("issue").textContent = paired ? "邀请设备" : "生成配对码";
  el("enter").hidden = paired;
  el("enter").disabled = busy || connecting;
  el("choices").style.gridTemplateColumns = paired ? "1fr" : "";
  el("entry").hidden = !idle || !entering;
  el("issued").hidden = pairing.step !== "issued";
  el("code").textContent = pairing.code || "";
  el("confirm").hidden = pairing.step !== "confirm";
  el("peer").textContent = pairing.peer || "";
  el("approve").disabled = busy;
  el("waiting").hidden = !["joining","starting"].includes(pairing.step);
  el("waiting").textContent = pairing.step === "joining" ? "请在发码设备上确认。" : "正在请求配对…";
  el("cancel").hidden = idle && !entering && !adding;
  el("cancel").disabled = busy || connecting || pairing.step === "starting";
  el("hint").hidden = !idle || entering || paired;
  el("autostart").checked = autostart;
  el("count").textContent = policy.excluded_apps.length ? policy.excluded_apps.length + " 个应用" : "";
  el("appsLabel").textContent = device.endsWith("Mac") ? "按前台应用名或 Bundle ID 排除，用逗号隔开" : "按剪贴板来源的程序名排除，用逗号隔开";
  if (document.activeElement !== el("apps")) el("apps").value = policy.excluded_apps.join(", ");
  validate();
}

window.render = next => {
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

el("digits").oninput = () => {
  el("digits").value = el("digits").value.replace(/\D/g, "").slice(0, 6);
  validate();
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
  validate();
};
el("cancel").onclick = () => {
  entering = false;
  adding = false;
  el("digits").value = "";
  if (view.status.pairing.step !== "idle") submit("cancel");
  else draw();
};
el("approve").onclick = () => submit("confirm");
el("retry").onclick = () => submit("retry");
el("pause").onclick = () => send("pause");
el("add").onclick = () => {
  adding = true;
  draw();
};
el("autostart").onchange = event => send("autostart", { enabled: event.target.checked });
el("save").onclick = () => {
  send("exclude", { names: el("apps").value });
  document.querySelector("details").open = false;
};
send("ready");
