const hero = document.querySelector('[data-sky]');

if (hero) {
  const cell = { w: 11, h: 18 };
  const glyphs = [
    { ch: '.', weight: 46, alpha: 0.35 },
    { ch: '·', weight: 30, alpha: 0.5 },
    { ch: '+', weight: 12, alpha: 0.55 },
    { ch: '*', weight: 9, alpha: 0.7 },
    { ch: '✦', weight: 3, alpha: 0.9 },
  ];
  const total = glyphs.reduce((sum, g) => sum + g.weight, 0);
  const lyra = [
    [0, 0, '✦', 1], [-2, 2, '*', 0.85], [2, 2, '*', 0.85],
    [-1, 5, '*', 0.8], [4, 5, '*', 0.8], [1, 8, '*', 0.75],
  ];

  const paint = () => {
    const width = hero.clientWidth;
    const height = Math.max(0, hero.clientHeight - 80);
    if (!width || !height) return;
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const layers = [document.createElement('canvas'), document.createElement('canvas')];
    const contexts = layers.map((c) => {
      c.width = Math.round(width * dpr);
      c.height = Math.round(height * dpr);
      const ctx = c.getContext('2d');
      ctx.scale(dpr, dpr);
      ctx.font = '15px ui-monospace, Menlo, monospace';
      ctx.textBaseline = 'top';
      return ctx;
    });

    let seed = 20260702;
    const random = () => {
      seed = (seed * 1664525 + 1013904223) >>> 0;
      return seed / 4294967296;
    };
    const pick = () => {
      let r = random() * total;
      for (const g of glyphs) {
        r -= g.weight;
        if (r <= 0) return g;
      }
      return glyphs[0];
    };

    const cols = Math.ceil(width / cell.w);
    const rows = Math.ceil(height / cell.h);
    for (let y = 0; y < rows; y++) {
      for (let x = 0; x < cols; x++) {
        if (random() >= 0.022) continue;
        const g = pick();
        const ctx = contexts[random() < 0.3 ? 1 : 0];
        ctx.fillStyle = `rgba(207, 227, 255, ${g.alpha})`;
        ctx.fillText(g.ch, x * cell.w, y * cell.h);
      }
    }
    const ox = Math.max(4, cols - 14);
    for (const [dx, dy, ch, alpha] of lyra) {
      contexts[0].fillStyle = `rgba(207, 227, 255, ${alpha})`;
      contexts[0].fillText(ch, (ox + dx) * cell.w, (2 + dy) * cell.h);
    }
    hero.style.setProperty('--sky-a', `url(${layers[0].toDataURL()})`);
    hero.style.setProperty('--sky-b', `url(${layers[1].toDataURL()})`);
  };

  let timer = 0;
  let lastWidth = 0;
  new ResizeObserver(() => {
    if (hero.clientWidth === lastWidth) return;
    lastWidth = hero.clientWidth;
    clearTimeout(timer);
    timer = setTimeout(paint, 150);
  }).observe(hero);
}
