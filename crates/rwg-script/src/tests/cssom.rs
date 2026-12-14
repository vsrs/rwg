//! Migration oracle: the prior JS declaration scanner, independent of Rust.

use super::*;

#[test]
fn cssom_changed_writes_notify_the_host_and_unchanged_text_does_not() {
    let e = engine();
    let before = e.host.borrow().updates;
    e.eval("globalThis.s=new Element(10).style;s.color='red';s.color='red';s.cssText='width:1px';s.removeProperty('width');s.removeProperty('absent')").unwrap();
    assert_eq!(e.host.borrow().updates - before, 3);
}

const REFERENCE: &str = r#"
globalThis.reference=text=>{
  const out=[]; let depth=0, quote='', start=0;
  for(let i=0;i<=text.length;i++) {
    const c=text[i];
    if(quote){if(c==='\\')i++;else if(c===quote)quote='';continue;}
    if(c==='"'||c==="'")quote=c;
    else if(c==='(')depth++;
    else if(c===')')depth=Math.max(0,depth-1);
    else if(i===text.length||(c===';'&&depth===0)) {
      const d=text.slice(start,i);start=i+1;const colon=d.indexOf(':');if(colon<0)continue;
      let name=d.slice(0,colon).trim(), value=d.slice(colon+1).trim();
      if(!name.startsWith('--'))name=name.toLowerCase();
      const imp=/!\s*important\s*$/i.exec(value);
      if(imp)value=value.slice(0,imp.index).trim();
      if(name&&value)out.push([name,value,!!imp]);
    }
  }
  return out;
};
globalThis.render=ds=>ds.map(([n,v,p])=>n+': '+v+(p?' !important':'')+';').join(' ');
"#;

#[test]
fn cssom_matches_previous_js_scanner_for_boundary_inputs() {
    let e = engine();
    e.eval(REFERENCE).unwrap();
    assert_eq!(e.eval(r#"
      const names=['color','WIDTH','--Case','--case','\u0130','\u039f\u03a3','unknown'];
      const values=['','red','"a;b:c"',"'it\\'s;x'",'f(g(a;b),c)','f(a;b',
        '"unterminated','x ! IMPORTANT','"!important"',')x','\uFEFFx\uFEFF','\u0085x\u0085'];
      const spaces=[' ','\t\n','\uFEFF','\u00a0','\u0085'];
      globalThis.el=new Element(10); globalThis.s=el.style;
      for(const name of names)for(const value of values)for(const ws of spaces){
        const raw=ws+name+ws+':'+ws+value+ws+'; color: blue; color: green !important;';
        el.setAttribute('style',raw); const ds=reference(raw);
        if(s.cssText!==render(ds)||s.length!==ds.length)throw Error(JSON.stringify({raw,ds,text:s.cssText}));
        for(let i=0;i<ds.length;i++)if(s.item(i)!==ds[i][0]||s[i]!==ds[i][0])throw Error('item');
        for(const key of [...ds.map(d=>d[0]),'absent']){
          const last=ds.filter(d=>d[0]===key).pop();
          if(s.getPropertyValue(key)!==(last?last[1]:''))throw Error('value '+JSON.stringify(raw));
          if(s.getPropertyPriority(key)!==(last&&last[2]?'important':''))throw Error('priority');
        }
        s.setProperty('--next','v','important');ds.push(['--next','v',true]);
        if(el.getAttribute('style')!==render(ds))throw Error('write');
      }
      true
    "#).unwrap(), "true");
}

#[test]
fn cssom_coercions_can_mutate_dom_without_changing_snapshot_order() {
    let e = engine();
    assert_eq!(
        e.eval(
            r#"
      const el=new Element(10), s=el.style;
      el.setAttribute('style','color: red; width: 1px;');
      const priority={toString(){el.setAttribute('style','height: 99px;');return 'IMPORTANT'}};
      s.setProperty('color','blue',priority);
      const snapshot=el.getAttribute('style');
      let calls=0;
      const name={toString(){calls++;return calls===1?'color':'width'}};
      const old=s.removeProperty(name);
      s.setProperty('color','',{toString(){throw Error('unused priority')}});
      [snapshot,old,calls,el.hasAttribute('style')]
    "#
        )
        .unwrap(),
        r#"["width: 1px; color: blue !important;","blue",2,false]"#
    );
}

#[test]
#[ignore = "manual real-QuickJS CSSOM retained heap measurement"]
fn cssom_heap_probe() {
    let source = std::env::var("RWG_PRELUDE_HEAP_SOURCE")
        .map(|path| std::fs::read_to_string(path).unwrap())
        .unwrap_or_else(|_| PRELUDE.to_owned());
    for declarations in [1, 10, 100] {
        let rt = Runtime::new().unwrap();
        let context = Context::full(&rt).unwrap();
        context.with(|ctx| {
            install_globals(
                &ctx,
                &Rc::new(RefCell::new(MockHost::default())),
                &Rc::default(),
                &Rc::new(Cell::new(1)),
                &Diagnostics::default(),
            )
            .unwrap();
            ctx.eval::<(), _>(source.as_str()).catch(&ctx).unwrap();
        });
        let eval = |text: &str| context.with(|ctx| ctx.eval::<(), _>(text).catch(&ctx).unwrap());
        rt.run_gc();
        let base = rt.memory_usage().memory_used_size;
        eval(&format!("globalThis.raw=Array.from({{length:{declarations}}},(_,i)=>'--k'+i+': Value'+i+';').join(' ');
          globalThis.items=Array.from({{length:1000}},(_,i)=>new Element(100+i));
          for(const el of items){{el.setAttribute('style',raw);el.style.getPropertyValue('--k0')}}"));
        rt.run_gc();
        let warm = rt.memory_usage().memory_used_size;
        eval(
            "for(const el of items){el.style.getPropertyValue('--k0');el.style.setProperty('--k0','Next')}",
        );
        let before_gc = rt.memory_usage().memory_used_size;
        rt.run_gc();
        let retained = rt.memory_usage().memory_used_size;
        eval("items=null;raw=null;__rwgResetPageSubscriptions()");
        rt.run_gc();
        let cleanup = rt.memory_usage().memory_used_size;
        println!(
            "cssom_heap declarations={declarations} items=1000 base={base} warm={warm} before_gc={before_gc} retained={retained} cleanup={cleanup}"
        );
        assert!(cleanup < retained);
    }
}
