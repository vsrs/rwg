function Functions() {
  const labels = ["sin", "cos", "tan", "^", "abs", "ln", "log10"];
  return <div class="functions">
    {labels.map(label => <button key={label}>{label}</button>)}
    <span>rad</span>
  </div>;
}
$("#science").patch(<Functions/>);
