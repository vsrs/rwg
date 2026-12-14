import { label } from "./labels.js";

export class Counter extends Element {
  count = 0;
  this(props) { this.caption = props.caption; }
  ["on click at button"]() {
    this.componentUpdate({ count: this.count + 1 });
  }
  render() {
    return <section class="counter">
      <button>{this.caption}</button>
      <span class="value">{label(this.count)}</span>
    </section>;
  }
}
