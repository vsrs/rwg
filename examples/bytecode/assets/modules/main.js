import { Counter } from "./counter.js";
import { label } from "./labels.js";
$("#app").patch(<Counter />);
$("#url").textContent = import.meta.url;
globalThis.helperWorks = label(42);
