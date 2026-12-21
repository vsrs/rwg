// The native gesture must still be on the stack when the request is made.
(() => {
  let next = 0, pending;
  window.performDrag = options => new Promise((resolve, reject) => {
    if (options && options.image instanceof Element)
      options = { ...options, image: options.image.nid };
    const token = ++next;
    const error = __rwg_performDrag(options, token);
    if (error) throw new Error(error);
    if (!pending) pending = new Map();
    pending.set(token, { resolve, reject });
  });
  globalThis.__rwgResetDrags = () => { if (pending) pending.clear(); };
  globalThis.__rwgFinishDrag = (token, ok, message) => {
    const callback = pending && pending.get(token);
    if (!callback) return;
    pending.delete(token);
    if (ok) callback.resolve(message);
    else callback.reject(new Error(message));
  };
})();
