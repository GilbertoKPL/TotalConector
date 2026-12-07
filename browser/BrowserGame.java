import java.io.File;
import java.lang.reflect.Field;
import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.Arrays;

public final class BrowserGame {
    private BrowserGame() {}

    private static native void reportFps(int fps);

    public static void main(String[] args) throws Throwable {
        String home = "/files/totalconector-singleplayer";
        System.setProperty("user.home", home);
        File data = new File(home, ".minecraft");
        Files.createDirectories(data.toPath());
        File options = new File(data, "options.txt");
        if (!options.isFile()) {
            Files.write(options.toPath(), Arrays.asList(
                "music:0.0", "sound:0.0", "renderDistance:2", "limitFramerate:0",
                "fancyGraphics:false", "ao:0", "advancedOpengl:false", "particles:2",
                "clouds:false", "enableVsync:false", "snooperEnabled:false"
            ), StandardCharsets.US_ASCII);
        }

        // Start the WebGL-backed display before Minecraft opens its window.
        Class.forName("org.lwjgl.Sys");
        Class.forName("org.lwjgl.opengl.Display");
        Class<?> minecraft = Class.forName("net.minecraft.client.Minecraft");
        try {
            minecraft.getMethod("main", String[].class)
                .invoke(null, (Object) new String[] {"TotalConector", "-"});
            Thread monitor = new Thread(() -> monitorFps(minecraft), "FPS display");
            monitor.setDaemon(true);
            monitor.start();
        } catch (InvocationTargetException error) {
            throw error.getCause();
        }
    }

    private static void monitorFps(Class<?> minecraft) {
        try {
            // Names from the original, hash-pinned Minecraft 1.5.2 client.
            Method instance = minecraft.getMethod("x");
            Field frameRate = minecraft.getDeclaredField("ad");
            frameRate.setAccessible(true);
            Field world = minecraft.getField("e");
            Field menu = minecraft.getField("s");
            while (!Thread.currentThread().isInterrupted()) {
                Thread.sleep(1000);
                Object game = instance.invoke(null);
                boolean playing = game != null && world.get(game) != null && menu.get(game) == null;
                reportFps(playing ? frameRate.getInt(null) : -1);
            }
        } catch (InterruptedException error) {
            Thread.currentThread().interrupt();
        } catch (ReflectiveOperationException error) {
            System.err.println("Contador de FPS indisponível: " + error);
        }
    }
}
