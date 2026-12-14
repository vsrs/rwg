//! Public dataset behavior and frozen formulas from the previous JS handler.

use super::*;

#[test]
fn dataset_matches_previous_js_mapping_and_descriptors() {
    let e = engine();
    assert_eq!(e.eval(r#"
      const el=new Element(10), data=el.dataset;
      const names=['','rowId','row-id','Foo','foo-Bar','a--b','1','__proto__','constructor','\u00c9X','\u0391'];
      const attr=n=>'data-'+n.replace(/[A-Z]/g,c=>'-'+c.toLowerCase());
      const key=n=>n.slice(5).replace(/-([a-z])/g,(_,c)=>c.toUpperCase());
      for(const n of names){
        data[n]='value';
        if(el.getAttribute(attr(n))!=='value')throw Error('write');
        const expected=__rwg_attrs(10).map(([n])=>n).filter(n=>n.startsWith('data-')).map(key);
        if(JSON.stringify(Reflect.ownKeys(data))!==JSON.stringify(expected))throw Error('keys');
        if(data[n]!=='value'||!(n in data)||Object.getOwnPropertyDescriptor(data,n).value!=='value')throw Error('read');
        delete data[n];
      }
      Object.keys(data).length
    "#).unwrap(), "0");
}

#[test]
fn dataset_writes_and_removals_keep_host_update_notifications() {
    let e = engine();
    let before = e.host.borrow().updates;
    e.eval(
        "const d=new Element(10).dataset;d.rowId='one';d.rowId='one';delete d.rowId;delete d.rowId",
    )
    .unwrap();
    assert_eq!(e.host.borrow().updates - before, 4);
}

#[test]
#[ignore = "manual real-QuickJS dataset heap measurement"]
fn dataset_heap_probe() {
    for count in [1, 10, 100] {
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
            ctx.eval::<(), _>(PRELUDE).catch(&ctx).unwrap();
        });
        let eval = |src: &str| context.with(|ctx| ctx.eval::<(), _>(src).catch(&ctx).unwrap());
        rt.run_gc();
        let base = rt.memory_usage().memory_used_size;
        eval(&format!("globalThis.large='x'.repeat(1024);globalThis.items=Array.from({{length:1000}},(_,i)=>new Element(100+i));
          for(const el of items){{for(let i=0;i<{count};i++)el.setAttribute('data-row-'+i,'Value');
          for(let i=0;i<100;i++)el.setAttribute('other-'+i,large);el.dataset.rowId}}
        "));
        rt.run_gc();
        let warm = rt.memory_usage().memory_used_size;
        eval("for(const el of items){Object.keys(el.dataset);el.dataset.rowId='Next'}");
        let before_gc = rt.memory_usage().memory_used_size;
        rt.run_gc();
        let retained = rt.memory_usage().memory_used_size;
        eval("items=null;large=null;__rwgResetPageSubscriptions()");
        rt.run_gc();
        let cleanup = rt.memory_usage().memory_used_size;
        println!(
            "dataset_heap data={count} extra=100 items=1000 base={base} warm={warm} before_gc={before_gc} retained={retained} cleanup={cleanup}"
        );
        assert!(cleanup < retained);
    }
}
