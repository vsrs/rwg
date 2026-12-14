// Optional table sources. Objects/functions stay in this realm; native code
// receives plain data and calls providers only after releasing document borrows.
(() => {
  const sources = new Map(); // token -> { node, source, previous }
  const current = new Map(); // node -> selected token, including pending binds
  function native(node, token, op, data) {
    const r = __rwg_table(node, token, op, data);
    if (r[0] === "!") throw new Error(r.slice(1));
    return JSON.parse(r.slice(1));
  }
  function report(node, token, request, error, force = false) {
    // Closed generations are expected, including rejected old Promises.
    if (force) {
      try { native(node, "", "report", String(error)); } catch (_) {}
    } else native(node, token, "failure", { request, message: String(error) });
  }
  Object.defineProperty(Element.prototype, "dataSource", {
    configurable: true,
    get() { return sources.get(current.get(this.nid))?.source ?? null; },
    set(source) {
      let metadata = null;
      try {
        if (source != null) {
          if (typeof source !== "object" || typeof source.request !== "function")
            throw new TypeError("dataSource requires an object with request(request)");
          const schema = typeof source.schema === "function" ? source.schema() : source.schema;
          if (!Array.isArray(schema)) throw new TypeError("dataSource.schema must be an array");
          for (const name of ["isTree", "supportsSelectionSnapshots"])
            if (source[name] != null && typeof source[name] !== "boolean")
              throw new TypeError(`dataSource.${name} must be boolean`);
          for (const name of ["attach", "cancel", "detach", "find", "locate", "edit"])
            if (source[name] != null && typeof source[name] !== "function")
              throw new TypeError(`dataSource.${name} must be a function`);
          metadata = { schema, isTree: source.isTree === true,
            supportsLocate: typeof source.locate === "function",
            supportsSelectionSnapshots: source.supportsSelectionSnapshots === true };
        }
      } catch (e) {
        report(this.nid, "", "0", e, true);
        throw e;
      }
      const token = native(this.nid, "", "bind", metadata);
      sources.set(token, { node: this.nid, source: source ?? null, previous: current.get(this.nid) });
      current.set(this.nid, token);
    }
  });
  globalThis.__rwgTableCall = function(token, method, json) {
    const entry = sources.get(token);
    if (!entry) return "";
    const {node, source} = entry;
    if (method === "bound" || method === "failed") {
      if (method === "failed" && current.get(node) === token) {
        if (sources.has(entry.previous)) current.set(node, entry.previous);
        else current.delete(node);
      }
      if (method === "failed" || source == null) sources.delete(token);
      if (method === "bound" && source == null && current.get(node) === token) current.delete(node);
      return "";
    }
    const payload = JSON.parse(json);
    if (method === "detach") {
      sources.delete(token);
      if (current.get(node) === token) current.delete(node);
      if (!entry.attached) return "";
    }
    if (method === "attach") entry.attached = true;
    const sink = Object.freeze({
      get isAlive() { return native(node, token, "alive", null); },
      info: data => native(node, token, "info", data),
      rows: data => native(node, token, "rows", data),
      found: data => native(node, token, "found", data),
      edited: data => native(node, token, "edited", data),
      error: (request, message) => native(node, token, "error", {request, message: String(message)})
    });
    try {
      const fn = source?.[method];
      if (typeof fn !== "function") {
        if (!["attach", "cancel", "detach"].includes(method))
          throw new TypeError(`dataSource.${method} is unavailable`);
        return "";
      }
      const result = fn.call(source, method === "attach" ? sink : payload);
      // Providers reply through the sink. Returned Promises are observed for
      // errors without blocking the UI or creating a second reply mechanism.
      if (result != null && typeof result.then === "function")
        Promise.resolve(result).catch(e => report(node, token, payload?.id ?? "0", e, method === "detach"));
    } catch (e) {
      report(node, token, method === "cancel" || method === "detach" ? "0" : payload?.id ?? "0", e, method === "detach");
    }
    return "";
  };
})();
