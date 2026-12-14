import { Counter } from "./counter.js";
import { label } from "./labels.js";

$("#app").patch(<Counter caption="Click me" />);
$("#status").textContent = label(0) + " - " + import.meta.url;
