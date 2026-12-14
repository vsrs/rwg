// Native virtual-tree providers. Only plain bounded payloads cross the host.
(() => {
  const entries = new Map(), current = new Map();
  const previous = Object.getOwnPropertyDescriptor(Element.prototype, "dataSource");
  const isTree = e => __rwg_tag(e.nid) === "ul" && e.getAttribute("type")?.toLowerCase() === "tree";
  function native(node, token, op, data) {
    const result = __rwg_vtree(node, token, op, data);
    if (result[0] === "!") throw new Error(result.slice(1));
    return JSON.parse(result.slice(1));
  }
  function failure(node,token,id,error,force=false) {
    if (force) { try { native(node,"","report",String(error)); } catch (_) {} }
    else native(node,token,"error",{id,message:String(error)});
  }
  Object.defineProperty(Element.prototype,"dataSource",{
    configurable:true,
    get() { return isTree(this) ? entries.get(current.get(this.nid))?.source ?? null : previous?.get?.call(this) ?? null; },
    set(source) {
      if (!isTree(this)) {
        if (previous?.set) return previous.set.call(this,source);
        failure(this.nid,"","0","dataSource requires ul[type=tree]",true);
        throw new TypeError("dataSource requires ul[type=tree]");
      }
      let metadata=null;
      try {
        if (source!=null) {
          if (typeof source!=="object" || typeof source.requestChildren!=="function")
            throw new TypeError("tree dataSource requires requestChildren(request)");
          for (const name of ["attach","cancel","detach","locate","find","edit"])
            if (source[name]!=null && typeof source[name]!=="function") throw new TypeError(`tree dataSource.${name} must be a function`);
          const editableFields=source.editableFields ?? [];
          if (!Array.isArray(editableFields) || editableFields.some(f=>typeof f!=="string")) throw new TypeError("editableFields must be an array of field names");
          if(source.selectionSnapshots!=null && typeof source.selectionSnapshots!=="boolean")throw new TypeError("selectionSnapshots must be boolean");
          metadata={editableFields,options:source.options ?? null,selectionSnapshots:source.selectionSnapshots===true};
        }
      } catch(e) {failure(this.nid,"","0",e,true);throw e;}
      const token=native(this.nid,"","bind",metadata);
      entries.set(token,{node:this.nid,source:source??null,previous:current.get(this.nid),attached:false});
      current.set(this.nid,token);
    }
  });
  globalThis.__rwgTreeCall=function(token,method,json) {
    const entry=entries.get(token);if(!entry)return "";
    const {node,source}=entry;
    if(method==="bound"||method==="failed") {
      if(method==="failed" && current.get(node)===token) {
        if(entries.has(entry.previous)) current.set(node,entry.previous);else current.delete(node);
      }
      if(method==="failed"||source==null)entries.delete(token);
      if(method==="bound"&&source==null&&current.get(node)===token)current.delete(node);
      return "";
    }
    if(method==="detach") {
      entries.delete(token);if(current.get(node)===token)current.delete(node);
      if(!entry.attached)return "";
    }
    if(method==="attach")entry.attached=true;
    const payload=JSON.parse(json);
    const sink=Object.freeze({
      get isAlive(){return native(node,token,"alive",null);},
      children:reply=>native(node,token,"children",reply),
      invalidateChildren:parent=>native(node,token,"invalidate",parent??null),
      replaceChildren:(parent,items)=>native(node,token,"replace",{parent:parent??null,items}),
      located:reply=>native(node,token,"located",reply),
      edited:reply=>native(node,token,"edited",reply),
      error:(id,message)=>native(node,token,"error",{id,message:String(message)})
    });
    try {
      const fn=source?.[method];
      if(typeof fn!=="function") {
        if(!["attach","cancel","detach"].includes(method))throw new TypeError(`tree dataSource.${method} is unavailable`);
        return "";
      }
      const result=fn.call(source,method==="attach"?sink:payload);
      if(result!=null&&typeof result.then==="function")Promise.resolve(result).catch(e=>failure(node,token,payload?.id??"0",e,method==="detach"));
    }catch(e){failure(node,token,method==="cancel"||method==="detach"?"0":payload?.id??"0",e,method==="detach");}
    return "";
  };
  const reconcileKids=__rwg_reconcileKids;
  globalThis.__rwg_reconcileKids=function(parent,kids) {
    // Bound recipes are immutable; a parent render owns root inputs while the
    // native source owns its materialized body. Rebind to change recipes.
    if (__rwg_tag(parent)==="ul" && __rwg_getAttr(parent,"type")==="tree" && native(parent,"","managed",null)) return;
    return reconcileKids(parent,kids);
  };
})();
