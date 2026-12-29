/** Tells the main button under the mouse where the tip of the mouse is, for the yellow circle there. */
export function followTip() {
  document.addEventListener("pointermove", ({ target, clientX, clientY }) => {
    const button = target instanceof Element ? target.closest<HTMLElement>(".go") : null;
    if (!button) return;
    const { left, top } = button.getBoundingClientRect();
    button.style.setProperty("--x", `${clientX - left}px`);
    button.style.setProperty("--y", `${clientY - top}px`);
  }, { passive: true });
}
