// The JSON ABI shared by the tariff playground and invoice verifier.
export async function jsonModule(bytes) {
	const { instance } = await WebAssembly.instantiate(bytes, {});
	const { memory, tw_alloc, tw_free, tw_call } = instance.exports;
	const enc = new TextEncoder();
	const dec = new TextDecoder();

	return function call(request) {
		const input = enc.encode(request);
		const ptr = tw_alloc(input.length);
		new Uint8Array(memory.buffer, ptr, input.length).set(input);
		const packed = tw_call(ptr, input.length);
		tw_free(ptr, input.length);
		const outPtr = Number(packed >> 32n);
		const outLen = Number(packed & 0xffffffffn);
		const text = dec.decode(new Uint8Array(memory.buffer, outPtr, outLen));
		tw_free(outPtr, outLen);
		return text;
	};
}
