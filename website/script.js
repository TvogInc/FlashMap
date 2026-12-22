document.documentElement.classList.add("js");

const platformTabs = [...document.querySelectorAll(".platform-tab")];
const platformPanels = [...document.querySelectorAll(".install-content")];
const copyStatus = document.querySelector(".copy-status");
const navToggle = document.querySelector(".menu-toggle");
const nav = document.querySelector(".primary-nav");
let statusTimer;

function selectPlatform(tab, moveFocus = false) {
  const platform = tab.dataset.platform;
  platformTabs.forEach((item) => {
    const selected = item === tab;
    item.classList.toggle("is-active", selected);
    item.setAttribute("aria-selected", String(selected));
    item.tabIndex = selected ? 0 : -1;
  });
  platformPanels.forEach((panel) => {
    const selected = panel.dataset.panel === platform;
    panel.classList.toggle("is-active", selected);
    panel.hidden = !selected;
  });
  if (moveFocus) tab.focus();
}

platformTabs.forEach((tab, index) => {
  tab.addEventListener("click", () => selectPlatform(tab));
  tab.addEventListener("keydown", (event) => {
    if (!["ArrowLeft", "ArrowRight", "Home", "End"].includes(event.key)) return;
    event.preventDefault();
    const nextIndex = event.key === "Home"
      ? 0
      : event.key === "End"
        ? platformTabs.length - 1
        : (index + (event.key === "ArrowRight" ? 1 : -1) + platformTabs.length) % platformTabs.length;
    selectPlatform(platformTabs[nextIndex], true);
  });
});

document.querySelectorAll(".copy-button").forEach((button) => {
  button.addEventListener("click", async () => {
    const code = document.getElementById(button.dataset.copy);
    if (!code || !navigator.clipboard) {
      copyStatus.textContent = "Clipboard access is unavailable in this browser context.";
      return;
    }

    try {
      await navigator.clipboard.writeText(code.textContent);
      button.textContent = "Copied";
      copyStatus.textContent = "Install commands copied to clipboard.";
      clearTimeout(statusTimer);
      statusTimer = setTimeout(() => {
        button.textContent = "Copy";
        copyStatus.textContent = "";
      }, 2200);
    } catch {
      copyStatus.textContent = "Could not copy commands. Select the code and copy it manually.";
    }
  });
});

navToggle.addEventListener("click", () => {
  const expanded = navToggle.getAttribute("aria-expanded") === "true";
  navToggle.setAttribute("aria-expanded", String(!expanded));
  nav.classList.toggle("is-open", !expanded);
});

nav.querySelectorAll("a").forEach((link) => {
  link.addEventListener("click", () => {
    navToggle.setAttribute("aria-expanded", "false");
    nav.classList.remove("is-open");
  });
});

const tilt = document.querySelector("[data-tilt]");
const scene = tilt.querySelector(".map-scene");
const reducedMotion = window.matchMedia("(prefers-reduced-motion: reduce)");

if (window.matchMedia("(pointer: fine)").matches && !reducedMotion.matches) {
  tilt.addEventListener("pointermove", (event) => {
    const bounds = tilt.getBoundingClientRect();
    const x = (event.clientX - bounds.left) / bounds.width - 0.5;
    const y = (event.clientY - bounds.top) / bounds.height - 0.5;
    scene.style.transform = `rotateX(${10 - y * 5}deg) rotateY(${-12 + x * 7}deg)`;
  });
  tilt.addEventListener("pointerleave", () => {
    scene.style.transform = "";
  });
}
