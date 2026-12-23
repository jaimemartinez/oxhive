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

// Iconos propios, de trazo, en una rejilla de 24 × 24.
const ICONS = {
  hive: "M12 2.8l8 4.6v9.2l-8 4.6-8-4.6V7.4zM12 8l3.5 2v4L12 16l-3.5-2v-4z",
  vm: "M4 5h16v11H4zM9 20h6M12 16v4",
  iso: "M12 3a9 9 0 100 18 9 9 0 000-18zM12 9.5a2.5 2.5 0 100 5 2.5 2.5 0 000-5z",
  log: "M5 6h14M5 12h14M5 18h9",
  exit: "M10 4H5v16h5M14 8l4 4-4 4M18 12H9",
  disk: "M4 6h16v12H4zM7.5 14.5h5M16.5 14.5h.01",
  back: "M14.5 6l-6 6 6 6",
  more: "M5 11.5a.5.5 0 100 1 .5.5 0 000-1zM12 11.5a.5.5 0 100 1 .5.5 0 000-1zM19 11.5a.5.5 0 100 1 .5.5 0 000-1z",
  plus: "M12 5v14M5 12h14",
  clock: "M12 4a8 8 0 100 16 8 8 0 000-16zM12 8v4.5l3 1.7",
};
function icon(name) {
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("class", "icon");
  svg.setAttribute("aria-hidden", "true");
  const path = document.createElementNS(ns, "path");
  path.setAttribute("d", ICONS[name]);
  svg.append(path);
  return svg;
}
const btn = (label, onclick, kind = "", props = {}) => h("button", { type: "button", class: `btn ${kind}`, onclick, ...props }, label);
function meter(percent) {
  const bar = h("i", { class: percent > 85 && "high" });
  bar.style.width = `${Math.min(100, Math.max(0, percent))}%`;
  return h("div", { class: "meter", "aria-hidden": "true" }, bar);
}
const empty = (name, title, text, action) => h("div", { class: "empty" }, icon(name), h("h2", {}, title), h("p", { class: "muted" }, text), action);
const head = (title, ...rest) => h("div", { class: "head" }, h("div", { class: "title" }, h("h1", {}, title)), rest);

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
  const ok = h("button", { class: `btn ${danger ? "danger" : "primary"}` }, submit);
  const form = h("form", {
    onsubmit: async (e) => {
      e.preventDefault();
      ok.disabled = true;
      const close = await onsubmit(new FormData(form));
      ok.disabled = false;
      if (close) dlg.close();
    },
  }, h("h1", {}, title), content,
  h("div", { class: "actions" }, btn("Cancelar", () => dlg.close()), ok));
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
  const tiles = h("div", { class: "tiles num" });
  const body = h("div", { class: "card list" });
  let last = "";
  const tile = (label, value, note, percent) => h("div", { class: "card tile" },
    h("span", { class: "muted" }, label), h("b", {}, value), h("span", { class: "muted" }, note), percent !== undefined && meter(percent));
  return {
    el: [head("Máquinas", btn([icon("plus"), "Nueva máquina"], newVm, "primary")), tiles, body],
    async update() {
      const [n, vms] = await Promise.all([api("/node"), api("/vms")]);
      const on = vms.filter((v) => v.status !== "stopped").length;
      const memory = (n.memory_used / n.memory_total) * 100;
      tiles.replaceChildren(
        tile("En marcha", `${on} de ${vms.length}`, `${n.hostname ?? "Este equipo"}, ${n.os ?? ""}`),
        tile("Procesador", pct(n.cpu_percent), `${n.cores} núcleos`, n.cpu_percent),
        tile("Memoria", bytes(n.memory_used), `de ${bytes(n.memory_total)}`, memory));
      // Redibujar solo si algo cambió, para no quitar el foco del teclado.
      const key = JSON.stringify(vms);
      if (key === last) return;
      last = key;
      if (!vms.length) {
        body.replaceChildren(empty("vm", "Todavía no hay máquinas", "Crea la primera e instala en ella el sistema que quieras.", btn("Crear máquina", newVm, "primary")));
        return;
      }
      body.replaceChildren(...vms.map((v) => {
        const s = v.settings;
        const stopped = v.status === "stopped";
        return h("div", {},
          h("span", { class: `glyph ${stopped ? "" : "running"}` }, icon("vm")),
          h("a", { class: "grow", href: `#/vm/${v.id}` }, h("strong", {}, s.name),
            h("small", { class: "num" }, `${v.id}, ${s.cores} ${s.cores === 1 ? "núcleo" : "núcleos"}, ${bytes(s.memory_mib * 2 ** 20)}`)),
          !stopped && h("div", { class: "use num" }, `CPU ${pct(v.cpu_percent)}`, meter(v.cpu_percent)),
          vmState(v.status),
          stopped ? btn("Arrancar", () => power(v, "start", "Arrancar")) : btn("Apagar", () => power(v, "shutdown", "Apagar")));
      }));
    },
  };
}

function vmPage(id) {
  const bar = h("div", { class: "head" });
  const facts = h("dl", { class: "card facts" });
  const disks = h("section", { hidden: true });
  const snaps = h("section", { hidden: true });
  const con = createConsole(id);
  const panes = { Resumen: h("section", {}, con.el, facts), Discos: disks, "Instantáneas": snaps };
  const tabs = h("div", { class: "tabs", role: "group", "aria-label": "Secciones de la máquina" }, Object.keys(panes).map((name) =>
    h("button", { type: "button", "aria-pressed": String(name === "Resumen"), onclick: (e) => {
      for (const [n, el] of Object.entries(panes)) el.hidden = n !== name;
      for (const b of tabs.children) b.setAttribute("aria-pressed", String(b === e.currentTarget));
    } }, name)));
  let last = "";

  function drawHead(vm, stopped) {
    const act = (label, action, kind) => btn(label, () => power(vm, action, label), kind);
    const menu = h("details", { class: "menu" });
    const item = (label, enabled, onclick, danger) => h("button", { type: "button", class: danger && "error", disabled: !enabled, onclick: () => { menu.open = false; onclick(); } }, label);
    menu.append(h("summary", { class: "btn round", "aria-label": "Más acciones", title: "Más acciones" }, icon("more")), h("div", { class: "pop" },
      item("Reiniciar", !stopped, () => power(vm, "reset", "Reiniciar")),
      item("Forzar parada…", !stopped, () => confirmDialog(`Forzar la parada de ${vm.settings.name}`, "Es como quitarle la corriente: se pierde lo que no esté guardado.", "Forzar parada", () => power(vm, "stop", "Forzar parada")), true),
      item("Eliminar…", stopped, () => deleteVm(vm), true)));
    bar.replaceChildren(
      h("div", { class: "title" }, h("h1", {}, vm.settings.name), vmState(vm.status)),
      btn("Configurar", () => editVm(vm), "", { disabled: !stopped, title: stopped ? null : "Apaga la máquina para configurarla" }),
      ...(stopped ? [act("Arrancar", "start", "primary")]
        : [vm.status === "paused" ? act("Reanudar", "resume", "primary") : act("Pausar", "pause"), act("Apagar", "shutdown")]),
      menu);
  }

  function drawDisks(vm, stopped) {
    const add = () => openDialog("Añadir disco", diskFields(16), "Añadir", (f) => run("Añadir disco", `/vms/${id}/disks`, { method: "POST", body: readDisk(f) }));
    const grow = (d, i) => () => openDialog(`Ampliar disco ${i}`,
      [h("p", { class: "muted" }, "Después tendrás que ampliar la partición desde el sistema invitado."), field("Nuevo tamaño (GiB)", "size", { type: "number", min: d.size_gib + 1, max: 16384, value: d.size_gib + 10 })], "Ampliar",
      (f) => run("Ampliar disco", `/vms/${id}/disks/${i}/resize`, { method: "POST", body: { size_gib: Number(f.get("size")) } }));
    disks.replaceChildren(
      h("div", { class: "section" }, h("p", { class: "muted" }, stopped ? "Hasta 5 discos por máquina." : "Apaga la máquina para cambiar sus discos."),
        btn([icon("plus"), "Añadir disco"], add, "", { disabled: !stopped || vm.disks.length >= 5 })),
      h("div", { class: "card list" }, vm.disks.length ? vm.disks.map((d, i) => h("div", {}, h("span", { class: "glyph" }, icon("disk")),
        h("div", { class: "grow" }, h("strong", {}, `Disco ${i}`), h("small", { class: "num" }, `${d.size_gib} GiB, ${d.bus === "sata" ? "SATA" : "VirtIO"}`)),
        btn("Ampliar", grow(d, i), "", { disabled: !stopped }))) : empty("disk", "Sin discos", "Añade uno para instalar un sistema.")));
  }

  async function drawSnapshots(vm, stopped) {
    if (!stopped) {
      snaps.replaceChildren(h("div", { class: "card" }, empty("clock", "Máquina en marcha", "Apágala para ver sus instantáneas o crear una.")));
      return;
    }
    const list = await api(`/vms/${id}/snapshots`);
    const add = () => openDialog("Nueva instantánea",
      field("Nombre", "name", { maxlength: 40, pattern: "[A-Za-z0-9][A-Za-z0-9._\\-]*", title: "Letras, números, punto, guion o guion bajo", placeholder: "antes-de-actualizar" }), "Crear",
      (f) => run("Crear instantánea", `/vms/${id}/snapshots`, { method: "POST", body: { name: f.get("name") } }));
    snaps.replaceChildren(
      h("div", { class: "section" }, h("p", { class: "muted" }, "Guardan el estado de los discos para poder volver a él."),
        btn([icon("plus"), "Nueva instantánea"], add, "", { disabled: !vm.disks.length })),
      h("div", { class: "card list" }, list.length ? list.map((x) => {
        const url = `/vms/${id}/snapshots/${encodeURIComponent(x.name)}`;
        return h("div", {}, h("span", { class: "glyph" }, icon("clock")),
          h("div", { class: "grow" }, h("strong", {}, x.name), h("small", { class: "num" }, date(x.created))),
          btn("Restaurar", () => confirmDialog(`Restaurar «${x.name}»`, "Los discos volverán a ese momento y se perderán los cambios posteriores.", "Restaurar", () => run("Restaurar", `${url}/rollback`, { method: "POST" }))),
          btn("Eliminar", () => confirmDialog(`Eliminar «${x.name}»`, "La instantánea se borrará; el estado actual de los discos no cambia.", "Eliminar", () => run("Eliminar instantánea", url, { method: "DELETE" })), "danger"));
      }) : empty("clock", "Sin instantáneas", "Crea una antes de un cambio importante.")));
  }

  return {
    el: [h("a", { class: "back", href: "#/" }, icon("back"), "Máquinas"), bar, tabs, Object.values(panes)],
    stop: con.stop,
    async update(force) {
      const vm = await api(`/vms/${id}`);
      const s = vm.settings;
      const stopped = vm.status === "stopped";
      con.setRunning(!stopped);
      const net = s.network.mode === "none" ? "Sin red" : s.network.mode === "bridge" ? `Bridge ${s.network.bridge}`
        : `NAT${s.network.forwards.length ? `, puertos ${s.network.forwards.map((f) => `${f.host} → ${f.guest}`).join(", ")}` : ""}`;
      facts.replaceChildren(...[
        ["Procesador", stopped ? `${s.cores} núcleos` : `${pct(vm.cpu_percent)} de ${s.cores} núcleos`],
        ["Memoria", stopped ? bytes(s.memory_mib * 2 ** 20) : `${bytes(vm.memory_used)} de ${bytes(s.memory_mib * 2 ** 20)}`],
        ["Red", net], ["Firmware", s.firmware === "uefi" ? "UEFI" : "BIOS clásica"], ["Imagen ISO", s.iso ?? "Ninguna"], ["Identificador", String(vm.id)],
      ].map(([k, v]) => h("div", { class: "num" }, h("dt", {}, k), h("dd", {}, v))));
      // Lo interactivo solo se redibuja si algo cambió, para no perder el foco.
      const key = JSON.stringify([vm.status, s, vm.disks]);
      if (key === last && !force) return;
      last = key;
      drawHead(vm, stopped);
      drawDisks(vm, stopped);
      await drawSnapshots(vm, stopped);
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

  const cad = btn("Ctrl+Alt+Supr", () => {
    const k = ["ctrl", "alt", "delete"];
    send(...k.map((code) => ({ type: "key", code, down: true })), ...k.reverse().map((code) => ({ type: "key", code, down: false })));
  }, "", { disabled: true });
  const full = btn("Pantalla completa", () => box.requestFullscreen().then(() => img.focus(), () => {}), "", { disabled: true });

  (async () => {
    let url;
    while (alive) {
      if (running && !document.hidden && box.offsetParent) {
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
    el: h("div", { class: "card console" }, box, h("footer", {},
      h("span", { class: "muted grow" }, "Haz clic en la pantalla para usar el teclado."), cad, full)),
    setRunning(r) {
      if (r === running) return;
      running = r;
      cad.disabled = full.disabled = !r;
      queue = [];
      held.clear();
      box.replaceChildren(r ? "Conectando con la pantalla…" : "La máquina está parada");
    },
    stop() { alive = false; },
  };
}

function isosPage() {
  const body = h("div", { class: "card list" });
  const status = h("span", { class: "muted num", role: "status" });
  const input = h("input", { type: "file", accept: ".iso", hidden: true, onchange: () => { if (input.files[0]) upload(input.files[0]); input.value = ""; } });
  let last = "";
  const pick = btn([icon("plus"), "Subir ISO"], () => input.click(), "primary");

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
    el: [head("Imágenes ISO", status, input, pick), body],
    async update() {
      const list = await api("/isos");
      const key = JSON.stringify(list);
      if (key === last) return;
      last = key;
      body.replaceChildren(...(list.length ? list.map((i) => h("div", {}, h("span", { class: "glyph" }, icon("iso")),
        h("div", { class: "grow" }, h("strong", {}, i.name), h("small", { class: "num" }, bytes(i.size))),
        btn("Eliminar", () => confirmDialog(`Eliminar ${i.name}`, "El archivo se borrará del servidor.", "Eliminar", async () => {
          try { await api(`/isos/${encodeURIComponent(i.name)}`, { method: "DELETE" }); refresh(); return true; }
          catch (e) { toast(e.message, true); return false; }
        }), "danger"))) : [empty("iso", "Sin imágenes", "Sube la ISO del sistema que quieras instalar.")]));
    },
  };
}

function tasksPage() {
  const body = h("div", { class: "card list" });
  const label = { running: ["busy", "En curso"], ok: ["ok", "Correcta"], error: ["failed", "Error"] };
  const title = (t) => t.action.charAt(0).toUpperCase() + t.action.slice(1);
  return {
    el: [head("Actividad"), body],
    async update() {
      const list = await api("/tasks");
      body.replaceChildren(...(list.length ? list.map((t) => h("div", {},
        h("div", { class: "grow" }, h("strong", {}, title(t), t.vm !== null && ` (máquina ${t.vm})`), h("small", { class: "num" }, date(t.started)),
          t.message && h("div", { class: "error" }, t.message)),
        h("span", { class: `state ${label[t.state][0]}` }, label[t.state][1])))
        : [empty("log", "Sin actividad", "Aquí aparecerán las operaciones que hagas.")]));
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
  const link = (href, name, text) => h("a", { href, "aria-current": (href === hash || (href === "#/" && vm)) && "page" }, icon(name), text);
  root.replaceChildren(h("div", { class: "shell" },
    h("aside", { class: "side" }, h("div", { class: "brand" }, icon("hive"), "Oxhive"),
      h("nav", { "aria-label": "Principal" }, link("#/", "vm", "Máquinas"), link("#/isos", "iso", "Imágenes ISO"), link("#/tasks", "log", "Actividad")),
      h("button", { type: "button", onclick: async () => { await api("/logout", { method: "POST" }).catch(() => {}); showLogin(); } }, icon("exit"), "Salir")),
    h("main", {}, page.el)));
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
  }, h("header", {}, icon("hive"), h("h1", {}, "Oxhive"), h("p", { class: "muted" }, "Inicia sesión para continuar")),
  field("Usuario", "user", { value: "admin", autocomplete: "username" }),
  field("Contraseña", "password", { type: "password", autocomplete: "current-password", autofocus: true }),
  error, h("button", { class: "btn primary" }, "Entrar"));
  root.replaceChildren(h("div", { class: "login" }, form));
}

// Cerrar los menús al pulsar fuera o con Escape.
const closeMenus = (except) => document.querySelectorAll("details.menu[open]").forEach((m) => { if (m !== except) m.open = false; });
addEventListener("pointerdown", (e) => closeMenus(e.target.closest?.("details.menu")));
addEventListener("keydown", (e) => { if (e.key === "Escape") closeMenus(); });
addEventListener("hashchange", () => page && route());
setInterval(() => { if (page && !document.hidden) page.update().catch(() => {}); }, 2500);
api("/me").then(route, () => { if (!root.hasChildNodes()) showLogin(); });
