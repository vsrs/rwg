(() => {
  const dots = Array.from(document.querySelectorAll(".dot"));
  let origin;
  function update(now) {
    if (origin === undefined) origin = now;
    const t = (now - origin) / 1000;
    for (let i = 0; i < dots.length; i++) {
      const phase = i * 2.4 + t * (1 + (i % 7) * 0.15);
      const x = 332 + Math.round((80 + (i * 43) % 234) * Math.cos(phase));
      const y = 166 + Math.round((36 + (i * 29) % 114) * Math.sin(phase * 2));
      dots[i].setAttribute("style", "transform:translate(" + x + "px," + y + "px)");
    }
    requestAnimationFrame(update);
  }
  requestAnimationFrame(update);
})();
