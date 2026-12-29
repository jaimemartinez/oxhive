// What a machine is seen and used with, and what its system lacks for it.

import { api, attempt, bytes, field, h, openDialog, pct, select } from "./lib.js";
import { inFront, saveSettings } from "./together.js";
import { sendFile } from "./upload.js";

const CARDS = [["virtio", "VirtIO, follows the size of the window"], ["standard", "Standard, works with any system"], ["cirrus", "Cirrus, for systems older than 2000"]];
const POINTERS = [["tablet", "Exact position"], ["mouse", "Mouse, for systems without USB"]];

/** The one of a machine that says nothing is what there was before it could be chosen. */
export function seenFields(s) {
  const now = s ? { card: "standard", pointer: "tablet", tools: false, sound: false, ...s.screen } : { card: "virtio", pointer: "tablet", tools: true, sound: false };
  return [
    select("Video card", "card", CARDS, now.card),
    select("Pointer", "pointer", POINTERS, now.pointer),
    select("Clipboard and size", "tools", [["on", "Through the tools of its system"], ["", "Off"]], now.tools ? "on" : ""),
    select("Sound card", "sound", [["", "None"], ["on", "Heard in the page when it is asked for"]], now.sound ? "on" : ""),
    s && h("p", { class: "muted", "data-pc": "" }, "An installed system may need another driver after changing the video card."),
  ];
}
export const readSeen = (f) => ({ card: f.get("card"), pointer: f.get("pointer"), tools: f.get("tools") === "on", sound: f.get("sound") === "on" });

const waits = new Map();
/** Its firmware was asked to wait for whoever wants its boot menu: a little less than it does. */
export const menuWaits = (vm) => waits.set(vm.url, Date.now() + 18000);
export const menuWaiting = (vm) => Boolean(vm) && waits.get(vm.url) > Date.now();
export const menuDone = (vm) => waits.delete(vm.url);

const WINDOWS = /windows/i;
/** What it says that it is and, if it says nothing, what it was prepared for. */
export const isWindows = (vm) => (vm?.agent?.os ? WINDOWS.test(vm.agent.os) : vm?.settings.system === "windows");
/** What its virtual processor was prepared for, when there is something to say. */
export function preparedLines(vm) {
  // Only the processor of a PC has anything for it.
  if (vm.settings.arch) return [];
  if (vm.settings.system === "windows") return [["Prepared for", "Windows"]];
  if (!isWindows(vm)) return [];
  const waits = vm.next?.system === "windows";
  return [["Prepared for", ["Any system", h("small", {}, waits ? "Windows, from its next start" : "It has Windows inside. Choose it in Edit, System, and it will cost the node less")]]];
}
/** What is lost with this system, in one line, and what would give it back. `state` is that of the screen. */
export function lacks(vm, state) {
  // Its size is the one with which it was made, and its tools are ours.
  if (vm.settings.system === "android") return state.tools === false ? ["its buttons, its clipboard and its files are missing: our helper inside does not answer"] : [];
  const win = isWindows(vm), out = [], seen = { card: "standard", tools: false, ...vm.settings.screen };
  if (!seen.tools) out.push("the clipboard is not shared: the machine has no port for it (Hardware, Edit)");
  else if (state.tools === false) out.push(win ? "the clipboard is not shared: the SPICE agent does not answer inside (it is missing or stopped)" : "the clipboard is not shared: spice-vdagent does not answer inside");
  if (state.resizes === false) out.push(seen.card === "virtio" ? "the screen does not take the size of the window: its driver is missing" : "the screen does not take the size of the window: the video card cannot (Hardware, Edit)");
  // The installer of the drivers does not put its helper.
  else if (state.deaf) out.push(win && seen.card === "virtio" ? "the screen does not take the size of the window: the helper of its driver, vgpusrv, is not running" : "the screen did not take the size of the window");
  return out;
}

const DISC = /^virtio-win.*\.iso$/i, FROM = "https://github.com/virtio-win/virtio-win-pkg-scripts";
/** The drivers and tools for Windows. We neither carry them nor fetch them: their page is for people, and what is brought is checked. */
export const toolsDisc = (vm) => attempt((async () => {
  const at = `${vm.home.base}/isos`, isos = (await api(at)).filter((i) => DISC.test(i.name)), live = vm.status !== "stopped";
  const told = h("p", { class: "muted", role: "status" });
  const file = h("input", { type: "file", name: "file", accept: ".iso" });
  const disc = select("Disc", "disc", [...isos.map((i) => [i.name, i.name]), ["", "Another one, from this computer"]], isos.at(-1)?.name ?? "");
  const bring = h("div", {},
    h("p", {}, "Download the disc called virtio-win from ", h("a", { href: FROM, target: "_blank", rel: "noopener noreferrer" }, "the page of its authors"), ", and choose it here. It is theirs, with its own licences: it does not come with this server."),
    h("label", {}, h("span", {}, "File"), file),
    field("SHA-256, if they publish it", "sum", { autocomplete: "off", spellcheck: false, maxlength: 80 }));
  const chosen = () => { bring.hidden = Boolean(disc.querySelector("select").value); };
  disc.addEventListener("change", chosen);
  chosen();
  openDialog(`Tools for ${vm.settings.name}`, [
    h("p", {}, "The drivers of its screen, and the agent that shares the clipboard, takes files and follows the size of the window."), disc, bring,
    h("p", { class: "muted" }, `${live ? "The disc is in the drive from its next start." : "The disc is put in its drive."} Open it inside and run virtio-win-guest-tools.`),
    h("p", { class: "muted" }, "That program leaves out what makes the screen follow the window. If that happens, it is said under the screen, with a button to repair it: leave the disc in the drive."), told,
  ], "Put it in the drive", async (f) => {
    let name = f.get("disc");
    if (!name) {
      const it = file.files[0];
      if (!it) throw new Error("Choose the file of the disc");
      const sending = sendFile(at, it, (n, all) => { told.textContent = `Uploading, ${pct((n / all) * 100)} of ${bytes(all)}`; }, f.get("sum").trim());
      await sending.done;
      name = sending.name;
    }
    await saveSettings(vm, { ...inFront(vm, live), iso: name }, { at: live && "next-start" });
  });
})());

// Its folders in the disc, by the number that Windows gives itself; the first that is not newer is the one.
const HELPER = String.raw`@echo off
setlocal
title Size of the screen
net session >nul 2>&1
if errorlevel 1 (
  echo This needs an administrator: accept the question of Windows.
  powershell -NoProfile -Command "Start-Process -Verb RunAs -FilePath '%~f0'"
  exit /b
)
set "disc="
for %%d in (D E F G H I J K L M N O P Q R S T U V W X Y Z) do if not defined disc if exist "%%d:\viogpudo\" set "disc=%%d:\viogpudo"
if not defined disc (
  echo The disc virtio-win is not in the drive of this machine. Put it there and open this again.
  pause
  exit /b 1
)
for /f "tokens=3" %%b in ('reg query "HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion" /v CurrentBuildNumber') do set "build=%%b"
for /f "tokens=3" %%t in ('reg query "HKLM\SYSTEM\CurrentControlSet\Control\ProductOptions" /v ProductType') do set "kind=%%t"
set "for=w10"
if %build% GEQ 22000 set "for=w11"
if not "%kind%"=="WinNT" (
  set "for=2k16"
  if %build% GEQ 17763 set "for=2k19"
  if %build% GEQ 20348 set "for=2k22"
  if %build% GEQ 26100 set "for=2k25"
)
set "from=%disc%\%for%\%PROCESSOR_ARCHITECTURE%"
set "to=%ProgramFiles%\Virtio-Win\Screen size"
if not exist "%from%\vgpusrv.exe" (
  echo That disc has nothing for this Windows: %from%
  pause
  exit /b 1
)
md "%to%" 2>nul
net stop vgpusrv >nul 2>&1
copy /y "%from%\vgpusrv.exe" "%to%\" >nul && copy /y "%from%\viogpuap.exe" "%to%\" >nul
if errorlevel 1 (
  echo It could not be copied to %to%
  pause
  exit /b 1
)
"%to%\vgpusrv.exe" -i
sc query vgpusrv | find "RUNNING" >nul
if errorlevel 1 (echo Its service did not start.) else (echo Done. The screen follows the size of the window now.)
pause
`;
/** The installer of the drivers leaves out what makes the size work. `send` leaves a file on the desktop of the machine. */
export function sizeHelper(send) {
  openDialog("The size of the screen", [
    h("p", {}, "The installer of the drivers of this Windows leaves out the program that makes its screen follow the window. It is in the same disc, virtio-win, which has to be in the drive of the machine."),
    h("p", {}, "A small file, ", h("strong", {}, "screen-size.cmd"), ", is left on the desktop of the machine. Open it there and accept the question of Windows: it copies that program from the disc and installs it, with administrator rights."),
    h("details", {}, h("summary", {}, "Read all that it does"), h("pre", { class: "script", tabindex: 0 }, HELPER)),
  ], "Send the file", async () => { send(new File([HELPER.replace(/\n/g, "\r\n")], "screen-size.cmd")); });
}
