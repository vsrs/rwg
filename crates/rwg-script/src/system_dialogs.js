// Optional native file selection. The sync API blocks the calling script;
// the Async suffix returns a Promise. A replaced page abandons its callbacks.
(() => {
  let next = 0;
  let pending;
  function decode(response) {
    if (response[0] === "=") return JSON.parse(response.slice(1));
    const error = new Error(response.slice(1));
    error.name = "SystemDialogError";
    throw error;
  }
  function request(kind, options, token) {
    options = options === undefined ? {} : options;
    return kind === "folder" ? __rwg_folderDialog(options, token)
      : __rwg_fileDialog(kind === "save", options, token);
  }
  function synchronous(kind, options) {
    return decode(request(kind, options, 0));
  }
  function asynchronous(kind, options) {
    return new Promise((resolve, reject) => {
      if (next >= Number.MAX_SAFE_INTEGER) { reject(new Error("File dialog token exhausted")); return; }
      const token = ++next;
      if (!pending) pending = new Map();
      pending.set(token, { resolve, reject });
      try { decode(request(kind, options, token)); }
      catch (error) { pending.delete(token); reject(error); }
    });
  }
  window.openFile = options => synchronous("open", options);
  window.saveFile = options => synchronous("save", options);
  window.openFolder = options => synchronous("folder", options);
  window.openFileAsync = options => asynchronous("open", options);
  window.saveFileAsync = options => asynchronous("save", options);
  window.openFolderAsync = options => asynchronous("folder", options);
  globalThis.__rwgResetFileDialogs = () => { if (pending) pending.clear(); };
  globalThis.__rwgFinishFileDialog = (token, response) => {
    const callback = pending && pending.get(token);
    if (!callback) return;
    pending.delete(token);
    try { callback.resolve(decode(response)); }
    catch (error) { callback.reject(error); }
  };
})();
