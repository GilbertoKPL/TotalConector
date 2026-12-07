const start = document.getElementById("start-game");
const screen = document.getElementById("game-screen");
const fullscreen = document.getElementById("fullscreen");
const fpsCounter = document.getElementById("game-fps");
const progress = document.getElementById("boot-progress");
const status = document.getElementById("game-status");
const clientHash = "465378c9dc2f779ae1d6e8046ebc46fb53a57968";
const clientPath = "/str/minecraft-1.5.2.jar";

function loadRuntime() {
  return new Promise((resolve, reject) => {
    const script = document.createElement("script");
    script.src = "https://cjrtnc.leaningtech.com/5.0/loader.js";
    script.onload = resolve;
    script.onerror = () => reject(new Error("Java para navegador indisponível."));
    document.head.append(script);
  });
}

async function loadMinecraft() {
  const response = await fetch(`https://piston-data.mojang.com/v1/objects/${clientHash}/client.jar`);
  if (!response.ok) throw new Error("Falha ao baixar o Minecraft da Mojang.");
  const bytes = await response.arrayBuffer();
  const hash = new Uint8Array(await crypto.subtle.digest("SHA-1", bytes));
  const hex = Array.from(hash, (byte) => byte.toString(16).padStart(2, "0")).join("");
  if (hex !== clientHash) throw new Error("O cliente baixado não passou pela verificação.");
  return new Uint8Array(bytes);
}

fullscreen.addEventListener("click", () => screen.requestFullscreen().catch(() => {}));

start.addEventListener("click", async () => {
  if (!window.isSecureContext) {
    status.textContent = "Abra o teste via HTTPS ou localhost.";
    return;
  }
  start.disabled = true;
  progress.hidden = false;
  status.textContent = "Baixando o cliente original e preparando o Java…";
  try {
    const [, client] = await Promise.all([loadRuntime(), loadMinecraft()]);
    await cheerpjInit({
      version: 8,
      enableX11: true,
      status: "splash",
      overrideShortcuts: (event) => event.key === "F3",
      natives: {
        async Java_BrowserGame_reportFps(_library, fps) {
          fpsCounter.hidden = fps < 0;
          fpsCounter.textContent = fps < 0 ? "" : `${fps} FPS`;
        },
      },
      javaProperties: ["java.library.path=/app/singleplayer/native/"],
      libraries: { "libGL.so.1": "/app/singleplayer/assets/libgl4es.so" },
    });
    cheerpOSAddStringFile(clientPath, client);
    screen.hidden = false;
    fullscreen.hidden = !document.fullscreenEnabled;
    await cheerpjCreateDisplay(854, 480, document.getElementById("game-display"));
    progress.hidden = true;
    status.textContent = "Escolha Singleplayer na janela do Minecraft.";
    const classPath = ["/app/singleplayer/assets/boot.jar", clientPath,
      "/app/singleplayer/assets/lwjgl.jar", "/app/singleplayer/assets/lwjgl-util.jar"].join(":");
    const exit = await cheerpjRunMain("BrowserGame", classPath);
    status.textContent = exit === 0 ? "Sessão encerrada. Recarregue a página para jogar novamente."
      : `O Minecraft encerrou com o código ${exit}. Recarregue a página para tentar novamente.`;
  } catch (error) {
    status.textContent = `${error.message || error} Recarregue a página para tentar novamente.`;
  } finally {
    progress.hidden = true;
    fullscreen.hidden = true;
    fpsCounter.hidden = true;
  }
}, { once: true });
