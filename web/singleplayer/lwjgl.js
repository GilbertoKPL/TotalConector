const response = await fetch("/singleplayer/assets/liblwjgl.so");
if (!response.ok) throw new Error("Falha ao carregar LWJGL");
export default { wasmModule: await response.arrayBuffer() };
