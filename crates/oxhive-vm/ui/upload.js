// Sending a file to a node, with its progress. XMLHttpRequest because fetch does not report it.

/** The name that it will have there: only what is harmless in a folder. */
export const fileName = (file) => file.name.replace(/[^A-Za-z0-9._-]+/g, "_").replace(/^[^A-Za-z0-9]+/, "");

/** `path` is the folder in the API. `progress(sent, total)`. Gives { name, done, cancel }: `done` says
 * whether it ended, false if it was cancelled, and fails if it could not. */
export function sendFile(path, file, progress, sum, asItIs = false) {
  const name = fileName(file), x = new XMLHttpRequest();
  const done = new Promise((ok, no) => {
    x.open("PUT", `/api${path}/${encodeURIComponent(name)}${sum ? `?sha256=${encodeURIComponent(sum)}` : asItIs ? "?as_it_is=true" : ""}`);
    x.setRequestHeader("x-oxhive", "1");
    x.upload.onprogress = (e) => progress(e.loaded, e.total);
    x.onabort = () => ok(false);
    x.onerror = () => no(new Error(`${name}: the upload was interrupted`));
    x.onload = () => {
      if (x.status === 201) { ok(true); return; }
      let m = "the upload was interrupted";
      try { m = JSON.parse(x.responseText).error; } catch { /* no response */ }
      no(new Error(`${name}: ${m}`));
    };
    x.send(file);
  });
  // Whoever waits for it hears of the failure; nobody waiting is no error of the page.
  done.catch(() => {});
  return { name, done, cancel: () => x.abort() };
}

/** What the node says of a file from its beginning, without uploading the rest. */
export const lookAt = (path, file, most) => new Promise((ok, no) => {
  const x = new XMLHttpRequest();
  x.open("POST", `/api${path}`);
  x.setRequestHeader("x-oxhive", "1");
  x.onerror = () => no(new Error("There is no connection to the server"));
  x.onload = () => {
    let v = {};
    try { v = JSON.parse(x.responseText); } catch { /* no response */ }
    x.status === 200 ? ok(v) : no(new Error(v.error ?? "The node did not answer what is in that file"));
  };
  x.send(file.slice(0, most));
});
