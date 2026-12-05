// Vega website: reveal-on-scroll, copy buttons, live star count and release.
const root = document.documentElement;
root.classList.add("js");

const reduced = matchMedia("(prefers-reduced-motion: reduce)").matches;
const reveals = document.querySelectorAll(".reveal");
if (reduced || !("IntersectionObserver" in window)) {
  reveals.forEach((el) => el.classList.add("in"));
} else {
  const io = new IntersectionObserver(
    (entries) => {
      for (const e of entries) {
        if (e.isIntersecting) {
          e.target.classList.add("in");
          io.unobserve(e.target);
        }
      }
    },
    { rootMargin: "0px 0px -8% 0px" },
  );
  reveals.forEach((el) => io.observe(el));
}

// Copy buttons copy the text of the <pre> in the same terminal, minus prompts and comments.
document.querySelectorAll("[data-copy]").forEach((btn) => {
  btn.addEventListener("click", async () => {
    const pre = btn.closest(".term")?.querySelector("pre");
    if (!pre) return;
    const text = [...pre.childNodes]
      .filter((n) => !(n.nodeType === 1 && (n.classList.contains("c") || n.classList.contains("p"))))
      .map((n) => n.textContent)
      .join("")
      .split("\n")
      .map((l) => l.trimEnd())
      .filter(Boolean)
      .join("\n");
    try {
      await navigator.clipboard.writeText(text);
      const label = btn.querySelector("span");
      const before = label.textContent;
      label.textContent = "Copied";
      setTimeout(() => (label.textContent = before), 1600);
    } catch {
      /* clipboard blocked: the text is still selectable */
    }
  });
});

// GitHub data, cached for an hour so visitors don't hit the API rate limit.
const REPO = "diegoaybar/vega";
async function cached(key, url) {
  try {
    const hit = JSON.parse(sessionStorage.getItem(key) || "null");
    if (hit && Date.now() - hit.t < 3600e3) return hit.v;
  } catch {}
  const res = await fetch(url, { headers: { Accept: "application/vnd.github+json" } });
  if (!res.ok) throw new Error(res.status);
  const v = await res.json();
  try {
    sessionStorage.setItem(key, JSON.stringify({ t: Date.now(), v }));
  } catch {}
  return v;
}

cached("vega-repo", `https://api.github.com/repos/${REPO}`)
  .then((r) => {
    const n = r.stargazers_count;
    if (!n) return; // "Star 0" helps nobody; the button still links to the repo
    const text = n >= 1000 ? (n / 1000).toFixed(n >= 10000 ? 0 : 1) + "k" : String(n);
    document.querySelectorAll("[data-stars]").forEach((el) => {
      el.textContent = text;
      el.hidden = false;
    });
  })
  .catch(() => {});

cached("vega-release", `https://api.github.com/repos/${REPO}/releases/latest`)
  .then((r) => {
    const tag = r.tag_name;
    const date = new Date(r.published_at).toLocaleDateString("en-US", { month: "long", day: "numeric", year: "numeric" });
    document.querySelectorAll("[data-version]").forEach((el) => (el.textContent = tag));
    document.querySelectorAll("[data-release-date]").forEach((el) => (el.textContent = date));
    const dmg = r.assets?.find((a) => a.name.endsWith(".dmg"));
    if (dmg) {
      const mb = (dmg.size / 1048576).toFixed(1) + " MB";
      document.querySelectorAll("[data-dmg-size]").forEach((el) => (el.textContent = mb));
      document.querySelectorAll("[data-dmg]").forEach((el) => (el.href = dmg.browser_download_url));
    }
    document.querySelectorAll("[data-asset]").forEach((el) => {
      const asset = r.assets?.find((a) => a.name.endsWith(el.dataset.asset));
      if (asset) el.href = asset.browser_download_url;
    });
  })
  .catch(() => {});

document.querySelectorAll("[data-year]").forEach((el) => (el.textContent = new Date().getFullYear()));
