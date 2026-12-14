import { label } from "./labels.js";
export class Counter extends Element {
  count = 0;
  ["on click at button"]() {
    this.componentUpdate({ count: this.count + 1 });
  }
  render() {
    return <section class="counter">
      <button>Increment</button><span class="value">{label(this.count)}</span>
    </section>;
  }
}
