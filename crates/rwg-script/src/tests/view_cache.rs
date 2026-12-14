//! Bounds, weak identity and lifetime of style/dataset views.

use super::*;

#[test]
fn cold_views_are_reclaimable_while_their_wrappers_stay_live() {
    let e = engine();
    e.eval(
        "globalThis.items=Array.from({length:1000},(_,i)=>new Element(100+i));
         globalThis.first=new WeakRef(items[0].style);
         for(const x of items){x.style;x.dataset}",
    )
    .unwrap();
    e.rt.run_gc();
    assert_eq!(e.eval("first.deref()===undefined").unwrap(), "true");
    assert_eq!(e.eval("__rwgViews.strong.size").unwrap(), "256");
    assert_eq!(
        e.eval("[...__rwgViews.byNode.values()].reduce((n,s)=>n+s.size,0)")
            .unwrap(),
        "256"
    );
}

#[test]
fn held_views_and_detached_methods_survive_eviction_and_gc() {
    let e = engine();
    e.eval(
        "globalThis.a=new Element(10); a.style.fontSize='12px'; a.dataset.rowId='old';
         globalThis.style=a.style; globalThis.data=a.dataset;
         globalThis.get=style.getPropertyValue; globalThis.set=style.setProperty;
         for(let i=0;i<1000;i++){const x=new Element(100+i);x.style;x.dataset}",
    )
    .unwrap();
    e.rt.run_gc();
    assert_eq!(
        e.eval(
            "set('font-size','14px'); data.rowId='new';
         [a.style===style,a.dataset===data,get('font-size'),a.dataset.rowId]"
        )
        .unwrap(),
        "[true,true,\"14px\",\"new\"]"
    );
    e.eval(
        "globalThis.onlyMethod=new Element(11).style.setProperty;
         for(let i=0;i<1000;i++){const x=new Element(2000+i);x.style;x.dataset}",
    )
    .unwrap();
    e.rt.run_gc();
    assert_eq!(
        e.eval("onlyMethod('color','red'); new Element(11).style.color")
            .unwrap(),
        "\"red\""
    );
}

#[test]
fn limits_zero_one_and_two_obey_lru_and_shared_view_accounting() {
    let e = engine();
    assert_eq!(
        e.eval(
            "[0,1,2].every(limit=>{
           const cache=new __rwgViewCache(limit);
           const a=new Element(10), b=new Element(11), c=new Element(12);
           const style=cache.get(a,'style',__rwgStyle);
           cache.get(a,'dataset',__rwgDataset); cache.get(b,'style',__rwgStyle);
           if(cache.get(a,'style',__rwgStyle)!==style) return false;
           cache.get(c,'dataset',__rwgDataset);
           return cache.strong.size===limit &&
             [...cache.byNode.values()].reduce((n,s)=>n+s.size,0)===limit;
         })"
        )
        .unwrap(),
        "true"
    );
    assert_eq!(
        e.eval(
            "globalThis.cache=new __rwgViewCache(2);
         globalThis.a=new Element(20); globalThis.b=new Element(21); globalThis.c=new Element(22);
         globalThis.ar=new WeakRef(cache.get(a,'style',__rwgStyle));
         globalThis.br=new WeakRef(cache.get(b,'style',__rwgStyle));
         cache.get(a,'style',__rwgStyle); cache.get(c,'dataset',__rwgDataset);
         [ar.deref()!==undefined,br.deref()===undefined]"
        )
        .unwrap(),
        "[true,true]"
    );
}

#[test]
fn retarget_drop_and_page_reset_release_strong_entries() {
    let e = engine();
    assert_eq!(
        e.eval(
            "globalThis.a=__rwg_makeElement(10); globalThis.old=a.style;
         a.nid=11; globalThis.next=a.style;
         [old!==next,__rwgViews.strong.has(old),__rwgViews.strong.has(next)]"
        )
        .unwrap(),
        "[true,false,true]"
    );
    assert_eq!(
        e.eval(
            "const duplicate=new Element(11); duplicate.style; duplicate.dataset;
         __rwgDropNode(11); [__rwgViews.strong.size,__rwgViews.byNode.size]"
        )
        .unwrap(),
        "[0,0]"
    );
    assert_eq!(
        e.eval(
            "a.style; a.dataset; __rwgResetPageSubscriptions();
         [__rwgViews.strong.size,__rwgViews.byNode.size,__rwgViews.index.has(a)]"
        )
        .unwrap(),
        "[0,0,false]"
    );
}

fn context(source: &str) -> (Runtime, Context) {
    let rt = Runtime::new().unwrap();
    let context = Context::full(&rt).unwrap();
    context.with(|ctx| {
        let host = Rc::new(RefCell::new(MockHost::default()));
        install_globals(
            &ctx,
            &host,
            &Rc::default(),
            &Rc::new(Cell::new(1)),
            &Diagnostics::default(),
        )
        .unwrap();
        ctx.eval::<(), _>(source).catch(&ctx).unwrap();
    });
    (rt, context)
}

/// Policy comparison uses actual QuickJS, with wrappers deliberately live.
#[test]
#[ignore = "manual view-cache policy timing and QuickJS heap measurement"]
fn view_cache_policy_probe() {
    use std::time::Instant;
    for count in [1000, 10000] {
        for limit in [64, 128, 256, 512] {
            let marker = "new __rwgViewCache(256)";
            assert_eq!(PRELUDE.matches(marker).count(), 1);
            let source = PRELUDE.replacen(marker, &format!("new __rwgViewCache({limit})"), 1);
            let (rt, context) = context(&source);
            let eval = |src: &str| context.with(|ctx| ctx.eval::<(), _>(src).catch(&ctx).unwrap());
            rt.run_gc();
            let base = rt.memory_usage().memory_used_size;
            eval(&format!(
                "globalThis.items=Array.from({{length:{count}}},(_,i)=>new Element(100+i)); for(const x of items){{x.setAttribute('style','font-size:12px');x.setAttribute('data-row-id','row')}}"
            ));
            rt.run_gc();
            let wrappers = rt.memory_usage().memory_used_size;
            let mut cold = Vec::new();
            let mut hot = Vec::new();
            let mut hot128 = Vec::new();
            for _ in 0..3 {
                let start = Instant::now();
                eval("for(const x of items){x.style.fontSize;x.dataset.rowId}");
                cold.push(start.elapsed().as_micros());
                eval("for(let i=0;i<16;i++){items[i].style;items[i].dataset}");
                let start = Instant::now();
                eval(
                    "for(let r=0;r<100;r++)for(let i=0;i<16;i++){items[i].style.fontSize;items[i].dataset.rowId}",
                );
                hot.push(start.elapsed().as_micros());
                eval("for(let i=0;i<128;i++){items[i].style;items[i].dataset}");
                let start = Instant::now();
                eval(
                    "for(let r=0;r<20;r++)for(let i=0;i<128;i++){items[i].style.fontSize;items[i].dataset.rowId}",
                );
                hot128.push(start.elapsed().as_micros());
            }
            rt.run_gc();
            let used = rt.memory_usage().memory_used_size;
            let strong = context
                .with(|ctx| ctx.eval::<usize, _>("__rwgViews.strong.size"))
                .unwrap();
            assert!(strong <= limit);
            cold.sort_unstable();
            hot.sort_unstable();
            hot128.sort_unstable();
            eval("items=null; __rwgResetPageSubscriptions()");
            rt.run_gc();
            let cleanup = rt.memory_usage().memory_used_size;
            println!(
                "view_cache_policy items={count} limit={limit} base={base} wrappers={wrappers} used={used} cleanup={cleanup} strong={strong} cold_us={} hot16_us={} hot128_us={}",
                cold[1], hot[1], hot128[1]
            );
        }
    }
}
