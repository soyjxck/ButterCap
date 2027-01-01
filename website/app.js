const screenshot = document.querySelector(".screenshot");
const themes = document.querySelector(".showcase figcaption");

themes.addEventListener("click", (event) => {
  const button = event.target.closest("button[data-image]");
  if (!button) return;

  for (const choice of themes.querySelectorAll("button")) {
    choice.setAttribute("aria-pressed", String(choice === button));
  }
  const image = screenshot.querySelector("img");
  image.src = screenshot.href = "assets/" + button.dataset.image;
  image.alt = button.textContent + " dashboard showing Orbit with a 117 FPS limit and a frame-time graph";
});
themes.hidden = false;

// The graph uses an exported Orbit session. Both axes and the readout come from the same samples.
async function showRecording() {
  const response = await fetch("assets/Orbit.csv");
  if (!response.ok) throw new Error("Recording unavailable");
  const rows = (await response.text()).trim().split(/\r?\n/).slice(1);
  const samples = rows.map((row) => {
    const [, elapsed, duration, , fps] = row.split(",").map(Number);
    return { elapsed, duration, fps };
  });
  const start = samples[0].elapsed;
  const span = samples.at(-1).elapsed - start;
  const target = 1000 / samples[0].fps;
  const durations = samples.map((s) => s.duration);
  const low = Math.floor(Math.min(...durations, target));
  const high = Math.ceil(Math.max(...durations, target));
  const x = (s) => (s.elapsed - start) / span;
  const y = (ms) => (high - ms) / (high - low);

  const trace = document.querySelector("#trace");
  const plot = trace.querySelector(".plot");
  const input = trace.querySelector("input");
  const output = trace.querySelector("output");
  const path = samples.map((s) => `${(x(s) * 1000).toFixed(2)},${(y(s.duration) * 180).toFixed(2)}`);
  plot.querySelector(".series").setAttribute("d", "M" + path.join(" L"));
  plot.querySelector(".guide").setAttribute("d", `M0,${y(target) * 180} H1000`);

  function inspect() {
    const sample = samples[input.valueAsNumber];
    const seconds = ((sample.elapsed - start) / 1000).toFixed(2);
    const ms = sample.duration.toFixed(2);
    plot.style.setProperty("--x", x(sample) * 100 + "%");
    plot.style.setProperty("--y", y(sample.duration) * 100 + "%");
    output.textContent = `${seconds} s  /  ${ms} ms`;
    input.setAttribute("aria-valuetext", `${ms} milliseconds at ${seconds} seconds`);
  }

  input.max = samples.length - 1;
  input.value = durations.indexOf(Math.max(...durations));
  input.addEventListener("input", inspect);
  input.addEventListener("pointermove", (event) => {
    if (event.pointerType !== "mouse" || event.buttons !== 0) return;
    input.value = Math.round((event.offsetX / input.clientWidth) * input.max);
    inspect();
  });
  inspect();
  trace.hidden = false;
  document.querySelector("#trace-hint span").hidden = false;
}

// The original CSV remains available without JavaScript or when opened directly from disk.
if (location.protocol !== "file:") {
  showRecording().catch(() => {
    document.querySelector("#trace-hint").textContent = "Download the Orbit recording to inspect each frame.";
  });
}
