// Resolves the user's Motion preference against Windows' "Animation effects"
// setting (exposed to the WebView as prefers-reduced-motion) and publishes
// the result as <html data-motion="full|reduced">. CSS and the scroll engine
// read that attribute, so the in-app setting can override the OS.
import type { Motion } from "@/bindings/Motion";

const query = () => window.matchMedia("(prefers-reduced-motion: reduce)");
let preference: Motion = "full";
let listening = false;

function publish(): void {
  const reduced = preference === "reduced" || (preference === "system" && query().matches);
  document.documentElement.dataset["motion"] = reduced ? "reduced" : "full";
}

export function applyMotion(pref: Motion): void {
  preference = pref;
  if (!listening) {
    query().addEventListener("change", publish);
    listening = true;
  }
  publish();
}

export function prefersReducedMotion(): boolean {
  const resolved = document.documentElement.dataset["motion"];
  return resolved ? resolved === "reduced" : query().matches;
}

/** True when Windows itself asks apps to reduce motion. */
export function systemReducesMotion(): boolean {
  return query().matches;
}
