class SharedCard extends Element {
  attached() { this.componentUpdate({ count: 0 }); }
  ["on click at button.increment"]() {
    this.componentUpdate({ count: (this.count || 0) + 1 });
  }
  render() {
    const name = this.getAttribute("name") || "Document";
    return <div class="card">
      <h2>{name}</h2>
      <p>Shared JS component - clicks: <span class="count">{this.count || 0}</span></p>
      <button class="increment">Count</button>
    </div>;
  }
}
