const inventory = {
  schema: "id name state zone qty min max cost team rev".split(" ").map(id => ({id, label:id, capabilities:{}})),
  revision: 0,
  attach(sink) { this.sink = sink; this.refresh(); },
  refresh() { this.sink.info({revision:++this.revision, rowCount:1000000}); },
  request(r) {
    const start = Number(r.range.start), end = Math.min(1000000, Number(r.range.end));
    const blocks = [];
    for (let p = start; p < end; p++) {
      const fields = {id:String(p+1), name:"Kit "+(p+1), state:"Ready", zone:"A"+(p%8),
        qty:String(p%250), min:"12", max:"250", cost:String(10+p%30), team:"North", rev:String(r.revision)};
      blocks.push({template:"row", rows:[{id:p+1, fields}]});
    }
    this.sink.rows({...r, start, blocks, reachedEnd:end===1000000});
  }
};
document.querySelector("#records").dataSource = inventory;
document.querySelector("#tree").dataSource = {
  attach(sink) { this.sink = sink; },
  requestChildren(r) {
    const start = Number(r.range.start), end = Math.min(100000, Number(r.range.end));
    const items = [];
    for (let p = start; p < end; p++)
      items.push({id:String(p+1), template:"file", fields:"Warehouse "+(p+1), children:false});
    this.sink.children({request:r, items, total:"100000", reachedEnd:end===100000});
  }
};
document.querySelector("#refresh").on("click", () => inventory.refresh());
const workspace = document.querySelector("#workspace");
for (const tab of ["log","notes"])
  document.querySelector("#"+tab).on("click", () => workspace.setAttribute("class",tab));
