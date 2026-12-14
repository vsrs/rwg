function calculate(op, a, b) {
  const result = app.calculate(op, a, b);
  const binary = ["+", "-", "*", "/", "^"].includes(op);
  $("#last").textContent = binary ? a + " " + op + " " + b : op + "(" + a + ")";
  return result === null ? NaN : result;
}
