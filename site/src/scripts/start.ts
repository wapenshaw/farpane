// The start page is complete without this. With it, the lake is a 3D scene that scrolls along.
const stage = document.querySelector<HTMLElement>(".stage");
const still = matchMedia("(prefers-reduced-motion: reduce)").matches;
const saves = (navigator as { connection?: { saveData?: boolean } }).connection?.saveData;

if (stage && !still && !saves && document.createElement("canvas").getContext("webgl2", { failIfMajorPerformanceCaveat: true })) {
  import("./lake")
    .then(({ open }) => open(stage))
    .catch((error) => {
      document.documentElement.classList.remove("alive");
      console.error("The page stays without its 3D scene:", error);
    });
}

// The header has the lake behind it at the top, and a dark ground once the page moves under it.
const ground = () => document.documentElement.classList.toggle("scrolled", scrollY > 24);
addEventListener("scroll", ground, { passive: true });
ground();
