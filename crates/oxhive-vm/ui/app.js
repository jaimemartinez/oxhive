// Interfaz de Oxhive. Todo el texto se inserta como nodos, nunca como HTML.

const root = document.getElementById("app");
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

function h(tag, props = {}, ...children) {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(props)) {
    if (v === undefined || v === null || v === false) continue;
    if (k.startsWith("on")) el.addEventListener(k.slice(2), v);
    else if (k === "class") el.className = v;
    else if (k === "value") el.value = v;
    else el.setAttribute(k, v === true ? "" : v);
  }
  el.append(...children.flat(Infinity).filter((c) => c !== null && c !== undefined && c !== false));
  return el;
}

// ---- API ----

async function api(path, { method = "GET", body, raw } = {}) {
  const headers = { "x-oxhive": "1" };
  if (body !== undefined && !raw) headers["content-type"] = "application/json";
  const res = await fetch(`/api${path}`, { method, headers, body: raw ? body : JSON.stringify(body) });
  if (res.status === 401 && path !== "/login") {
    showLogin();
    throw new Error("Sesión caducada");
  }
  if (!res.ok) {
    const text = await res.text();
    let message = text;
    try { message = JSON.parse(text).error; } catch { /* no era JSON */ }
    throw new Error(message || `Error ${res.status}`);
  }
  if (res.status === 204 || res.status === 201) return null;
  return res.headers.get("content-type")?.includes("json") ? res.json() : res.blob();
}

function toast(message, bad = false) {
  const el = h("div", { class: `toast ${bad ? "bad" : ""}` }, message);
  document.getElementById("toasts").append(el);
  setTimeout(() => el.remove(), bad ? 9000 : 3500);
}

/** Lanza una operación y espera a que su tarea termine. Devuelve si fue bien. */
async function run(label, path, options) {
  try {
    const { task: id } = await api(path, options);
    for (;;) {
      const t = await api(`/tasks/${id}`);
      if (t.state === "ok") { toast(`${label}: hecho`); break; }
      if (t.state === "error") throw new Error(t.message);
      await sleep(300);
    }
    refresh();
    return true;
  } catch (e) {
    toast(`${label}: ${e.message}`, true);
    refresh();
    return false;
  }
}

// ---- Formato ----

const bytes = (n) => {
  const u = ["B", "KiB", "MiB", "GiB", "TiB"];
  let i = 0;
  while (n >= 1024 && i < u.length - 1) { n /= 1024; i++; }
  return `${n.toLocaleString("es", { maximumFractionDigits: i > 2 ? 1 : 0 })} ${u[i]}`;
};
const date = (s) => new Date(s * 1000).toLocaleString("es", { dateStyle: "short", timeStyle: "medium" });
const pct = (n) => `${Math.round(n)} %`;
const STATUS = { stopped: "Parada", running: "En marcha", paused: "En pausa", starting: "Arrancando" };
const vmState = (s) => h("span", { class: `state ${s === "stopped" || s === "running" || s === "paused" ? s : "busy"}` }, STATUS[s] ?? "Sin respuesta");

// ---- Diálogos ----

/** `onsubmit` recibe el FormData y devuelve true para cerrar. */
function openDialog(title, content, submit, onsubmit, danger = false) {
  const ok = h("button", { class: danger ? "danger" : "primary" }, submit);
  const form = h("form", {
    onsubmit: async (e) => {
      e.preventDefault();
      ok.disabled = true;
      const close = await onsubmit(new FormData(form));
      ok.disabled = false;
      if (close) dlg.close();
    },
  }, h("h1", {}, title), content,
  h("div", { class: "actions" }, h("button", { type: "button", onclick: () => dlg.close() }, "Cancelar"), ok));
  const dlg = h("dialog", { onclose: () => dlg.remove() }, form);
  document.body.append(dlg);
  dlg.showModal();
}

const field = (label, name, props = {}) => h("label", {}, label, h("input", { name, required: true, ...props }));
const select = (label, name, options, value) => {
  const s = h("select", { name }, options.map(([v, t]) => h("option", { value: v }, t)));
  s.value = value;
  return h("label", {}, label, s);
};

async function settingsFields(s) {
  const [isos, node] = await Promise.all([api("/isos"), api("/node")]);
  const net = s?.network ?? { mode: "user", forwards: [] };
  const mode = select("Red", "net", [["user", "NAT"], ...(node.bridge_supported ? [["bridge", "Bridge"]] : []), ["none", "Sin red"]], net.mode);
  const forwards = field("Puertos publicados en este equipo (host:máquina)", "forwards", {
    required: false, placeholder: "2222:22, 8000:80",
    pattern: "\\s*(\\d+:\\d+\\s*(,\\s*\\d+:\\d+\\s*)*)?",
    title: "Pares host:máquina separados por comas",
    value: (net.forwards ?? []).map((f) => `${f.host}:${f.guest}`).join(", "),
  });
  const bridge = field("Nombre del bridge", "bridge", { required: false, value: net.bridge ?? "" });
  const sync = () => {
    const m = mode.lastChild.value;
    forwards.hidden = m !== "user";
    bridge.hidden = m !== "bridge";
    forwards.style.display = forwards.hidden ? "none" : "";
    bridge.style.display = bridge.hidden ? "none" : "";
  };
  mode.addEventListener("change", sync);
  sync();
  return [
    field("Nombre", "name", { maxlength: 63, pattern: "[A-Za-z0-9][A-Za-z0-9._\\-]*", title: "Letras, números, punto, guion o guion bajo", value: s?.name ?? "" }),
    h("div", { class: "row" },
      field("Núcleos", "cores", { type: "number", min: 1, max: 128, value: s?.cores ?? 2 }),
      field("Memoria (MiB)", "memory", { type: "number", min: 64, max: 1048576, value: s?.memory_mib ?? 2048 })),
    h("div", { class: "row" },
      select("Imagen ISO", "iso", [["", "Ninguna"], ...isos.map((i) => [i.name, i.name])], s?.iso ?? ""),
      select("Arrancar primero desde", "boot", [["disk", "Disco"], ["cdrom", "ISO"]], s?.boot ?? "disk")),
    select("Firmware", "firmware", [...(node.uefi_supported ? [["uefi", "UEFI (recomendado)"]] : []), ["bios", "BIOS clásica"]],
      s?.firmware ?? (node.uefi_supported ? "uefi" : "bios")),
    mode, forwards, bridge,
  ];
}

function readSettings(f) {
  const mode = f.get("net");
  const network = { mode };
  if (mode === "bridge") network.bridge = f.get("bridge").trim();
  if (mode === "user") {
    network.forwards = f.get("forwards").split(",").map((p) => p.trim()).filter(Boolean).map((p) => {
      const [host, guest] = p.split(":").map(Number);
      return { host, guest };
    });
  }
  return {
    name: f.get("name"), cores: Number(f.get("cores")), memory_mib: Number(f.get("memory")),
    iso: f.get("iso") || null, boot: f.get("boot"), firmware: f.get("firmware"), network,
  };
}

const diskFields = (size) => h("div", { class: "row" },
  field("Disco (GiB)", "size", { type: "number", min: 1, max: 16384, value: size }),
  select("Conexión del disco", "bus", [["virtio", "VirtIO (rápido)"], ["sata", "SATA (compatible)"]], "virtio"));
const readDisk = (f) => ({ size_gib: Number(f.get("size")), bus: f.get("bus") });

const guard = (fn) => () => fn().catch((e) => toast(e.message, true));

const newVm = guard(async () => {
  openDialog("Nueva máquina", [await settingsFields(), diskFields(32)], "Crear", (f) =>
    run("Crear máquina", "/vms", { method: "POST", body: { settings: readSettings(f), disks: [readDisk(f)] } }));
});

const editVm = (vm) => guard(async () => {
  openDialog(`Configurar ${vm.settings.name}`, await settingsFields(vm.settings), "Guardar", (f) =>
    run("Guardar", `/vms/${vm.id}`, { method: "PUT", body: readSettings(f) }));
})();

function deleteVm(vm) {
  openDialog(`Eliminar ${vm.settings.name}`, [
    h("p", {}, "Se borrarán la máquina, todos sus discos y sus instantáneas. No se puede deshacer."),
    field(`Escribe «${vm.settings.name}» para confirmar`, "confirm", { autocomplete: "off" }),
  ], "Eliminar definitivamente", async (f) => {
    if (f.get("confirm") !== vm.settings.name) { toast("El nombre no coincide", true); return false; }
    const ok = await run("Eliminar", `/vms/${vm.id}`, { method: "DELETE" });
    if (ok) location.hash = "#/";
    return ok;
  }, true);
}

function confirmDialog(title, text, label, action) {
  openDialog(title, h("p", {}, text), label, action, true);
}

// ---- Páginas. Cada una devuelve { el, update } ----

const power = (vm, action, label) => run(label, `/vms/${vm.id}/power/${action}`, { method: "POST" });

function vmsPage() {
  const node = h("div", { class: "node num" });
  let last = "";
  const body = h("div", { class: "panel scroll" });
  return {
    el: [h("div", { class: "bar" }, h("h1", {}, "Máquinas"), h("button", { class: "primary", onclick: newVm }, "Nueva máquina")), node, body],
    async update() {
      const [n, vms] = await Promise.all([api("/node"), api("/vms")]);
      node.replaceChildren(
        h("span", {}, h("b", {}, n.hostname ?? "Este equipo"), ` ${n.os ?? ""}`),
        h("span", {}, "CPU ", h("b", {}, pct(n.cpu_percent)), ` de ${n.cores} núcleos`),
        h("span", {}, "Memoria ", h("b", {}, bytes(n.memory_used)), ` de ${bytes(n.memory_total)}`));
      // Redibujar solo si algo cambió, para no quitar el foco del teclado.
      const key = JSON.stringify(vms);
      if (key === last) return;
      last = key;
      if (!vms.length) {
        body.replaceChildren(h("div", { class: "empty" }, "Todavía no hay máquinas.", h("br"),
          h("button", { onclick: newVm }, "Crear la primera")));
        return;
      }
      body.replaceChildren(h("table", {},
        h("thead", {}, h("tr", {}, ["Id", "Nombre", "Estado", "CPU", "Memoria", ""].map((t) => h("th", {}, t)))),
        h("tbody", {}, vms.map((v) => h("tr", {},
          h("td", { class: "num" }, String(v.id)),
          h("td", {}, h("a", { href: `#/vm/${v.id}` }, v.settings.name)),
          h("td", {}, vmState(v.status)),
          h("td", { class: "num" }, v.status === "stopped" ? `${v.settings.cores} núcleos` : `${pct(v.cpu_percent)} de ${v.settings.cores}`),
          h("td", { class: "num" }, v.status === "stopped" ? bytes(v.settings.memory_mib * 2 ** 20) : `${bytes(v.memory_used)} de ${bytes(v.settings.memory_mib * 2 ** 20)}`),
          h("td", {}, v.status === "stopped"
            ? h("button", { onclick: () => power(v, "start", "Arrancar") }, "Arrancar")
            : h("button", { onclick: () => power(v, "shutdown", "Apagar") }, "Apagar")))))));
    },
  };
}

function vmPage(id) {
  const bar = h("div", { class: "bar" });
  const info = h("div", { class: "panel" });
  const disks = h("div", { class: "panel" });
  const snaps = h("div", { class: "panel" });
  const con = createConsole(id);
  let last = "";
  return {
    el: [bar, h("div", { class: "detail" }, con.el, h("div", { class: "stack" }, info, disks, snaps))],
    stop: con.stop,
    async update(force) {
      const vm = await api(`/vms/${id}`);
      const s = vm.settings;
      const stopped = vm.status === "stopped";
      con.setRunning(!stopped);
      const usage = h("span", { class: "num usage" }, stopped ? "—" : `${pct(vm.cpu_percent)} CPU, ${bytes(vm.memory_used)}`);
      const old = info.querySelector(".usage");
      if (old) old.replaceWith(usage);
      // Solo se redibuja si algo cambió, para no perder el foco ni lo escrito.
      const key = JSON.stringify([vm.status, s, vm.disks]);
      if (key === last && !force) return;
      last = key;

      const b = (label, action, enabled = true) => h("button", { disabled: !enabled, onclick: () => power(vm, action, label) }, label);
      bar.replaceChildren(
        h("h1", {}, s.name), vmState(vm.status),
        ...(stopped
          ? [h("button", { class: "primary", onclick: () => power(vm, "start", "Arrancar") }, "Arrancar")]
          : [vm.status === "paused" ? b("Reanudar", "resume") : b("Pausar", "pause"), b("Reiniciar", "reset"), b("Apagar", "shutdown"),
            h("button", { class: "danger", onclick: () => confirmDialog(`Forzar la parada de ${s.name}`, "Es como quitarle la corriente: se pierde lo que no esté guardado.", "Forzar parada", () => power(vm, "stop", "Forzar parada")) }, "Forzar parada")]),
        h("button", { disabled: !stopped, onclick: () => editVm(vm) }, "Configurar"),
        h("button", { class: "danger", disabled: !stopped, onclick: () => deleteVm(vm) }, "Eliminar"));

      const net = s.network.mode === "none" ? "Sin red" : s.network.mode === "bridge" ? `Bridge ${s.network.bridge}`
        : `NAT${s.network.forwards.length ? `, puertos ${s.network.forwards.map((f) => `${f.host} → ${f.guest}`).join(", ")}` : ""}`;
      const rows = [["Uso", usage], ["Id", String(vm.id)], ["Núcleos", String(s.cores)], ["Memoria", bytes(s.memory_mib * 2 ** 20)], ["Firmware", s.firmware === "uefi" ? "UEFI" : "BIOS clásica"], ["ISO", s.iso ?? "Ninguna"], ["Red", net]];
      info.replaceChildren(h("h2", {}, "Resumen"), h("table", {}, h("tbody", {}, rows.map(([k, v]) =>
        h("tr", {}, h("th", { scope: "row" }, k), h("td", { class: "wrap" }, v))))));

      disks.replaceChildren(h("h2", {}, "Discos"),
        h("table", {}, h("tbody", {}, vm.disks.map((d, i) => h("tr", {},
          h("td", {}, `Disco ${i}`), h("td", { class: "num" }, `${d.size_gib} GiB`), h("td", {}, d.bus === "sata" ? "SATA" : "VirtIO"),
          h("td", {}, h("button", { disabled: !stopped, onclick: () => openDialog(`Ampliar disco ${i}`,
            field("Nuevo tamaño (GiB)", "size", { type: "number", min: d.size_gib + 1, max: 16384, value: d.size_gib + 10 }), "Ampliar",
            (f) => run("Ampliar disco", `/vms/${id}/disks/${i}/resize`, { method: "POST", body: { size_gib: Number(f.get("size")) } })) }, "Ampliar")))))),
        h("div", { class: "actions" }, h("button", { disabled: !stopped || vm.disks.length >= 5, onclick: () => openDialog("Añadir disco", diskFields(16), "Añadir",
          (f) => run("Añadir disco", `/vms/${id}/disks`, { method: "POST", body: readDisk(f) })) }, "Añadir disco")));

      if (!stopped) {
        snaps.replaceChildren(h("h2", {}, "Instantáneas"), h("p", { class: "muted" }, "Apaga la máquina para verlas o crear una."));
        return;
      }
      const list = await api(`/vms/${id}/snapshots`);
      snaps.replaceChildren(h("h2", {}, "Instantáneas"),
        list.length ? h("div", { class: "scroll" }, h("table", {}, h("tbody", {}, list.map((x) => {
          const url = `/vms/${id}/snapshots/${encodeURIComponent(x.name)}`;
          return h("tr", {}, h("td", { class: "wrap" }, x.name, h("br"), h("span", { class: "muted num" }, date(x.created))),
            h("td", {},
              h("button", { onclick: () => confirmDialog(`Restaurar «${x.name}»`, "Los discos volverán a ese momento y se perderán los cambios posteriores.", "Restaurar", () => run("Restaurar", `${url}/rollback`, { method: "POST" })) }, "Restaurar"), " ",
              h("button", { class: "danger", onclick: () => confirmDialog(`Eliminar «${x.name}»`, "La instantánea se borrará; el estado actual de los discos no cambia.", "Eliminar", () => run("Eliminar instantánea", url, { method: "DELETE" })) }, "Eliminar")));
        })))) : h("p", { class: "muted" }, "No hay ninguna."),
        h("div", { class: "actions" }, h("button", { disabled: !vm.disks.length, onclick: () => openDialog("Nueva instantánea",
          field("Nombre", "name", { maxlength: 40, pattern: "[A-Za-z0-9][A-Za-z0-9._\\-]*", title: "Letras, números, punto, guion o guion bajo", placeholder: "antes-de-actualizar" }), "Crear",
          (f) => run("Crear instantánea", `/vms/${id}/snapshots`, { method: "POST", body: { name: f.get("name") } })) }, "Nueva instantánea")));
    },
  };
}

// ---- Consola: capturas periódicas más eventos de teclado y ratón ----

const KEYS = {
  Enter: "ret", NumpadEnter: "kp_enter", Escape: "esc", Backspace: "backspace", Tab: "tab", Space: "spc", CapsLock: "caps_lock",
  Minus: "minus", Equal: "equal", BracketLeft: "bracket_left", BracketRight: "bracket_right", Backslash: "backslash",
  Semicolon: "semicolon", Quote: "apostrophe", Backquote: "grave_accent", Comma: "comma", Period: "dot", Slash: "slash", IntlBackslash: "less",
  ShiftLeft: "shift", ShiftRight: "shift_r", ControlLeft: "ctrl", ControlRight: "ctrl_r", AltLeft: "alt", AltRight: "alt_r", MetaLeft: "meta_l", MetaRight: "meta_r",
  ArrowUp: "up", ArrowDown: "down", ArrowLeft: "left", ArrowRight: "right", Home: "home", End: "end", PageUp: "pgup", PageDown: "pgdn",
  Insert: "insert", Delete: "delete", NumLock: "num_lock", NumpadAdd: "kp_add", NumpadSubtract: "kp_subtract", NumpadMultiply: "kp_multiply", NumpadDivide: "kp_divide", NumpadDecimal: "kp_decimal",
};
function qcode(code) {
  if (KEYS[code]) return KEYS[code];
  let m;
  if ((m = /^Key([A-Z])$/.exec(code))) return m[1].toLowerCase();
  if ((m = /^Digit(\d)$/.exec(code))) return m[1];
  if ((m = /^Numpad(\d)$/.exec(code))) return `kp_${m[1]}`;
  if (/^F([1-9]|1[0-2])$/.test(code)) return code.toLowerCase();
  return null;
}

function createConsole(id) {
  const img = h("img", { tabindex: 0, alt: "Pantalla de la máquina. Haz clic para usar el teclado.", draggable: "false" });
  const box = h("div", { class: "screen" }, "La máquina está parada");
  let running = false, alive = true, queue = [], sending = false;
  const held = new Set();

  // Una sola petición en vuelo: conserva el orden de las teclas y agrupa los movimientos.
  async function send(...events) {
    if (!running) return;
    for (const e of events) {
      if (e.type === "move" && queue.at(-1)?.type === "move") queue.pop();
      queue.push(e);
    }
    if (sending) return;
    sending = true;
    try {
      while (queue.length) await api(`/vms/${id}/input`, { method: "POST", body: queue.splice(0, 64) });
    } catch { queue = []; }
    sending = false;
  }
  const key = (e, down) => {
    const code = qcode(e.code);
    if (!code) return;
    e.preventDefault();
    down ? held.add(code) : held.delete(code);
    send({ type: "key", code, down });
  };
  img.addEventListener("keydown", (e) => key(e, true));
  img.addEventListener("keyup", (e) => key(e, false));
  // Al perder el foco se sueltan las teclas, o quedarían pulsadas en la máquina.
  img.addEventListener("blur", () => { send(...[...held].map((code) => ({ type: "key", code, down: false }))); held.clear(); });

  const position = (e) => {
    const r = img.getBoundingClientRect();
    const scale = Math.min(r.width / img.naturalWidth, r.height / img.naturalHeight);
    const axis = (p, start, size, natural) => {
      const used = natural * scale;
      return Math.round(Math.min(1, Math.max(0, (p - start - (size - used) / 2) / used)) * 32767);
    };
    return { type: "move", x: axis(e.clientX, r.left, r.width, img.naturalWidth), y: axis(e.clientY, r.top, r.height, img.naturalHeight) };
  };
  const button = (e, down) => {
    e.preventDefault();
    const name = ["left", "middle", "right"][e.button];
    if (name) send(position(e), { type: "button", button: name, down });
  };
  img.addEventListener("pointermove", (e) => img.naturalWidth && send(position(e)));
  img.addEventListener("pointerdown", (e) => { img.focus(); img.setPointerCapture(e.pointerId); button(e, true); });
  img.addEventListener("pointerup", (e) => button(e, false));
  img.addEventListener("contextmenu", (e) => e.preventDefault());
  img.addEventListener("wheel", (e) => {
    e.preventDefault();
    const b = e.deltaY < 0 ? "wheel-up" : "wheel-down";
    send({ type: "button", button: b, down: true }, { type: "button", button: b, down: false });
  }, { passive: false });

  const cad = h("button", { disabled: true, onclick: () => {
    const k = ["ctrl", "alt", "delete"];
    send(...k.map((code) => ({ type: "key", code, down: true })), ...k.reverse().map((code) => ({ type: "key", code, down: false })));
  } }, "Ctrl+Alt+Supr");

  (async () => {
    let url;
    while (alive) {
      if (running && !document.hidden) {
        try {
          const next = URL.createObjectURL(await api(`/vms/${id}/screen`));
          img.src = next;
          await img.decode().catch(() => {});
          if (url) URL.revokeObjectURL(url);
          url = next;
          if (running && !img.isConnected) box.replaceChildren(img);
        } catch { await sleep(1000); }
      }
      await sleep(250);
    }
    if (url) URL.revokeObjectURL(url);
  })();

  return {
    el: h("div", { class: "panel" }, box, h("div", { class: "bar under" },
      h("span", { class: "muted grow" }, "Haz clic en la pantalla para usar el teclado."), cad)),
    setRunning(r) {
      if (r === running) return;
      running = r;
      cad.disabled = !r;
      queue = [];
      held.clear();
      box.replaceChildren(r ? "Conectando con la pantalla…" : "La máquina está parada");
    },
    stop() { alive = false; },
  };
}

function isosPage() {
  const body = h("div", { class: "panel scroll" });
  const status = h("span", { class: "muted num", role: "status" });
  const input = h("input", { type: "file", accept: ".iso", hidden: true, onchange: () => { if (input.files[0]) upload(input.files[0]); input.value = ""; } });
  const pick = h("button", { class: "primary", onclick: () => input.click() }, "Subir ISO");

  // XMLHttpRequest porque fetch no informa del progreso de subida.
  function upload(file) {
    const name = file.name.replace(/[^A-Za-z0-9._-]+/g, "_").replace(/^[^A-Za-z0-9]+/, "");
    const x = new XMLHttpRequest();
    x.open("PUT", `/api/isos/${encodeURIComponent(name)}`);
    x.setRequestHeader("x-oxhive", "1");
    x.upload.onprogress = (e) => { status.textContent = `Subiendo ${name}: ${pct((e.loaded / e.total) * 100)}`; };
    x.onloadend = () => {
      pick.disabled = false;
      status.textContent = "";
      if (x.status === 201) toast(`${name}: subida`);
      else {
        let m = "se cortó la subida";
        try { m = JSON.parse(x.responseText).error; } catch { /* sin respuesta */ }
        toast(`${name}: ${m}`, true);
      }
      refresh();
    };
    pick.disabled = true;
    x.send(file);
  }

  return {
    el: [h("div", { class: "bar" }, h("h1", {}, "Imágenes ISO"), status, input, pick), body],
    async update() {
      const list = await api("/isos");
      body.replaceChildren(list.length ? h("table", {},
        h("thead", {}, h("tr", {}, ["Nombre", "Tamaño", ""].map((t) => h("th", {}, t)))),
        h("tbody", {}, list.map((i) => h("tr", {}, h("td", {}, i.name), h("td", { class: "num" }, bytes(i.size)),
          h("td", {}, h("button", { class: "danger", onclick: () => confirmDialog(`Eliminar ${i.name}`, "El archivo se borrará del servidor.", "Eliminar", async () => {
            try { await api(`/isos/${encodeURIComponent(i.name)}`, { method: "DELETE" }); refresh(); return true; }
            catch (e) { toast(e.message, true); return false; }
          }) }, "Eliminar")))))) : h("div", { class: "empty" }, "Sube la ISO del sistema que quieras instalar."));
    },
  };
}

function tasksPage() {
  const body = h("div", { class: "panel scroll" });
  const label = { running: ["busy", "En curso"], ok: ["ok", "Correcta"], error: ["failed", "Error"] };
  return {
    el: [h("div", { class: "bar" }, h("h1", {}, "Actividad")), body],
    async update() {
      const list = await api("/tasks");
      body.replaceChildren(list.length ? h("table", {},
        h("thead", {}, h("tr", {}, ["Inicio", "Operación", "Máquina", "Resultado"].map((t) => h("th", {}, t)))),
        h("tbody", {}, list.map((t) => h("tr", {}, h("td", { class: "num" }, date(t.started)), h("td", {}, t.action), h("td", { class: "num" }, t.vm === null ? "" : String(t.vm)),
          h("td", { class: "wrap left" }, h("span", { class: `state ${label[t.state][0]}` }, label[t.state][1]), t.message && h("div", { class: "error" }, t.message))))))
        : h("div", { class: "empty" }, "Aquí aparecerán las operaciones que hagas."));
    },
  };
}

// ---- Navegación ----

let page = null;

function refresh() {
  page?.update(true).catch((e) => toast(e.message, true));
}

function route() {
  page?.stop?.();
  const hash = location.hash || "#/";
  const vm = /^#\/vm\/(\d+)$/.exec(hash);
  page = vm ? vmPage(vm[1]) : hash === "#/isos" ? isosPage() : hash === "#/tasks" ? tasksPage() : vmsPage();
  const link = (href, text) => h("a", { href, "aria-current": (href === hash || (href === "#/" && vm)) && "page" }, text);
  root.replaceChildren(
    h("header", {}, h("div", {}, h("strong", {}, "Oxhive"),
      h("nav", {}, link("#/", "Máquinas"), link("#/isos", "ISOs"), link("#/tasks", "Actividad")),
      h("button", { onclick: async () => { await api("/logout", { method: "POST" }).catch(() => {}); showLogin(); } }, "Salir"))),
    h("main", {}, page.el));
  refresh();
}

function showLogin() {
  page?.stop?.();
  page = null;
  document.querySelectorAll("dialog").forEach((d) => d.close());
  const error = h("p", { class: "error", role: "alert" });
  const form = h("form", {
    onsubmit: async (e) => {
      e.preventDefault();
      const f = new FormData(form);
      try {
        await api("/login", { method: "POST", body: { user: f.get("user"), password: f.get("password") } });
        route();
      } catch (err) { error.textContent = err.message; }
    },
  }, field("Usuario", "user", { value: "admin", autocomplete: "username" }),
  field("Contraseña", "password", { type: "password", autocomplete: "current-password", autofocus: true }),
  error, h("button", { class: "primary" }, "Entrar"));
  root.replaceChildren(h("main", {}, h("div", { class: "panel login" }, h("h1", {}, "Oxhive"), form)));
}

addEventListener("hashchange", () => page && route());
setInterval(() => { if (page && !document.hidden) page.update().catch(() => {}); }, 2500);
api("/me").then(route, () => { if (!root.hasChildNodes()) showLogin(); });
