const toggle = document.getElementById("toggle");
const setting = document.getElementById("setting");
toggle.addEventListener("click", async () => {
  const enabled = toggle.dataset.enabled === "true";
  toggle.disabled = true;
  try {
    const response = await fetch("preference", {
      method: "PUT",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ enabled }),
    });
    if (!response.ok) throw new Error();
    toggle.dataset.enabled = String(!enabled);
    toggle.textContent = enabled ? "Kostenlos abbestellen" : "Kostenlos bestellen";
    setting.textContent = enabled ? "Aktiviert." : "Abbestellt.";
  } catch {
    setting.textContent = "Die Einstellung konnte nicht gespeichert werden. Bitte erneut versuchen.";
  } finally {
    toggle.disabled = false;
  }
});
