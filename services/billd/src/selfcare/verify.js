// Download the masked evidence only when the reader chooses a local calculation.
const button = document.querySelector("#verify");
const result = document.querySelector("#local");
button.textContent = "Mit diesem Gerät nachrechnen";
button.hidden = false;
button.addEventListener("click", async () => {
	button.disabled = true;
	result.textContent = "Prüfung läuft …";
	try {
		const [bundle, module] = await Promise.all([
			fetch(location.pathname + "/bundle", {
				credentials: "omit",
				cache: "no-store",
			}),
			fetch("/nachrechnen/telco.wasm", { credentials: "omit" }),
		]);
		if (!bundle.ok || !module.ok) throw Error();
		const bytes = new Uint8Array(await bundle.arrayBuffer());
		if (bytes.length > 512 * 1024) throw Error();
		const { instance } = await WebAssembly.instantiate(
			await module.arrayBuffer(),
		);
		const w = instance.exports;
		const input = w.tw_alloc(bytes.length);
		if (!input) throw Error();
		let output;
		try {
			new Uint8Array(w.memory.buffer, input, bytes.length).set(bytes);
			output = w.tw_call(input, bytes.length);
		} finally {
			w.tw_free(input, bytes.length);
		}
		const ptr = Number(output >> 32n);
		const length = Number(output & 0xffffffffn);
		if (!ptr) throw Error();
		let report;
		try {
			report = JSON.parse(
				new TextDecoder().decode(new Uint8Array(w.memory.buffer, ptr, length)),
			).ok;
		} finally {
			w.tw_free(ptr, length);
		}
		if (!report) throw Error();
		if (report.status === "match")
			result.textContent = "Lokal geprüft: Alle Positionen stimmen überein.";
		else if (report.status === "mismatch") {
			const lines = report.lines
				.filter((line) => !line.matches)
				.map((line) => line.line + 1);
			result.textContent = lines.length
				? "Lokale Abweichung bei Position " + lines.join(", ") + "."
				: "Lokale Abweichung bei den Summen.";
		} else if (report.status === "changed-book")
			result.textContent = "Der Preisbuch-Hash stimmt nicht überein.";
		else if (report.status === "missing-book")
			result.textContent = "Das ursprüngliche Preisbuch fehlt.";
		else if (report.status === "unsupported")
			result.textContent = "Dieses Prüfformat wird nicht unterstützt.";
		else throw Error();
	} catch {
		result.textContent =
			"Lokale Prüfung nicht verfügbar. Die Prüfung oben bleibt lesbar.";
	} finally {
		button.disabled = false;
	}
});
