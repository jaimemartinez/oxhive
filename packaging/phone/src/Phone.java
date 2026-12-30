import android.content.ClipData;
import android.content.IOnPrimaryClipChangedListener;
import android.graphics.Point;
import android.os.IBinder;
import android.os.Looper;
import android.os.PersistableBundle;
import android.os.SystemClock;
import android.view.IRotationWatcher;
import android.view.InputEvent;
import android.view.KeyCharacterMap;
import android.view.KeyEvent;
import android.view.MotionEvent;
import java.io.ByteArrayOutputStream;
import java.io.DataInputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.text.Normalizer;
import java.util.ArrayList;
import java.util.List;

/**
 * The hands of Oxhive inside of an Android, as its shell: buttons, text, clipboard, turning, files and applications.
 *
 * It speaks over its own standard input and output, which are the console of the machine and no network, in the words
 * of the tools that Linux and Windows have for this (src/screen/tools.rs), and some more of ours. What Android does not
 * publish is called by its name and by the kind of what it takes, because that changes from one version to the next.
 */
public final class Phone {
    static final int CLIPBOARD = 4, ANNOUNCE = 6, GRAB = 7, REQUEST = 8, FILE_START = 10, FILE_STATUS = 11, FILE_DATA = 12;
    /** Ours. */
    static final int BUTTON = 1001, WRITE = 1002, TURN = 1003, OFF = 1004, TOUCH = 1005, SCROLL = 1006, FILES = 1007, PIECE = 1008, TURNED = 1010, THERE = 1011, HERE = 1012;
    static final int TEXT = 1, HEAD = 20, MOST = 1 << 20;
    /** Clipboard on demand and choice of clipboard. */
    static final int CAPS = 1 << 2 | 1 << 5 | 1 << 6;
    static final String SHELL = "com.android.shell", OURS = "Oxhive";

    static OutputStream out;
    static int turned = -1;

    public static void main(String[] args) throws Exception {
        out = System.out;
        out.write("OXHIVE-PHONE-1\n".getBytes("UTF-8"));
        out.flush();
        Looper.prepareMainLooper();
        try {
            call(clipboard(), "addPrimaryClipChangedListener", new IOnPrimaryClipChangedListener.Stub() {
                public void dispatchPrimaryClipChanged() { copied(); }
            });
        } catch (Throwable e) { trouble(e); }
        try {
            Object display = service("window", "android.view.IWindowManager");
            Object now = call(display, "watchRotation", new IRotationWatcher.Stub() {
                public void onRotationChanged(int to) { turned = to; tellTurn(); }
            });
            turned = ((Integer) now).intValue();
        } catch (Throwable e) { trouble(e); }
        new Thread("hears") {
            public void run() {
                int end = 0;
                try { hear(new DataInputStream(System.in)); } catch (Throwable e) { trouble(e); end = 1; }
                System.exit(end);
            }
        }.start();
        Looper.loop();
    }

    static void trouble(Throwable e) {
        System.err.println(e);
        e.printStackTrace();
    }

    // ---- Its words ----

    static int word(DataInputStream in) throws IOException { return Integer.reverseBytes(in.readInt()); }

    /** Until something comes that is not of them: then whoever is at the other end wants the shell back. */
    static void hear(DataInputStream in) throws Exception {
        byte[] all = new byte[HEAD + MOST + 64 + 65536];
        int have = 0;
        while (true) {
            int port = word(in), size = word(in);
            if (port != 1 || size < 0 || size > 65536) return;
            in.readFully(all, have, size);
            have += size;
            while (have >= HEAD) {
                ByteBuffer b = ByteBuffer.wrap(all).order(ByteOrder.LITTLE_ENDIAN);
                int kind = b.getInt(4), length = b.getInt(16);
                // What fills the message that somebody left halfway.
                if (b.getInt(0) != 1) { have = 0; break; }
                if (length < 0 || length > MOST + 64) return;
                if (have < HEAD + length) break;
                byte[] body = new byte[length];
                System.arraycopy(all, HEAD, body, 0, length);
                have -= HEAD + length;
                System.arraycopy(all, HEAD + length, all, 0, have);
                try { obey(kind, body); } catch (Throwable e) { trouble(e); }
            }
        }
    }

    static synchronized void say(int kind, byte[] body) {
        try {
            ByteBuffer m = ByteBuffer.allocate(HEAD + body.length).order(ByteOrder.LITTLE_ENDIAN);
            m.putInt(1).putInt(kind).putLong(0).putInt(body.length).put(body);
            byte[] all = m.array();
            for (int at = 0; at < all.length; at += 2048) {
                int n = Math.min(2048, all.length - at);
                ByteBuffer c = ByteBuffer.allocate(8 + n).order(ByteOrder.LITTLE_ENDIAN);
                c.putInt(1).putInt(n).put(all, at, n);
                out.write(c.array());
            }
            out.flush();
        } catch (IOException e) { System.exit(1); }
    }

    static byte[] words(int... v) {
        ByteBuffer b = ByteBuffer.allocate(4 * v.length).order(ByteOrder.LITTLE_ENDIAN);
        for (int i = 0; i < v.length; i++) b.putInt(v[i]);
        return b.array();
    }

    static byte[] join(byte[] a, byte[] b) {
        byte[] c = new byte[a.length + b.length];
        System.arraycopy(a, 0, c, 0, a.length);
        System.arraycopy(b, 0, c, a.length, b.length);
        return c;
    }

    static void obey(int kind, byte[] body) throws Exception {
        ByteBuffer b = ByteBuffer.wrap(body).order(ByteOrder.LITTLE_ENDIAN);
        switch (kind) {
            case ANNOUNCE:
                if (b.getInt() != 0) {
                    say(ANNOUNCE, words(0, CAPS));
                    tellTurn();
                }
                break;
            // Somebody offers a text: it is asked for at once, because here whoever pastes does not wait.
            case GRAB:
                say(REQUEST, words(0, TEXT));
                break;
            case CLIPBOARD:
                b.getInt();
                if (b.getInt() == TEXT) {
                    copy(new String(body, 8, body.length - 8, "UTF-8"));
                }
                break;
            case REQUEST: {
                String text = pasted();
                say(CLIPBOARD, text == null ? words(0, 0) : join(words(0, TEXT), text.getBytes("UTF-8")));
                break;
            }
            case BUTTON: press(b.getInt()); break;
            case WRITE: write(new String(body, "UTF-8")); break;
            case TURN: {
                int to = b.getInt();
                run("cmd", "window", "user-rotation", to < 0 ? "free" : "lock", to < 0 ? "" : String.valueOf(to));
                break;
            }
            case TOUCH: touch(b); break;
            case SCROLL: scroll(b); break;
            case FILES: files(); break;
            case PIECE: { long at = b.getLong(); give(at, new String(body, 8, body.length - 8, "UTF-8")); break; }
            case OFF: run("svc", "power", "shutdown"); break;
            case FILE_START: begin(b.getInt(), new String(body, 4, body.length - 4, "UTF-8")); break;
            case FILE_DATA: { int id = b.getInt(); b.getLong(); more(id, body, 12); break; }
            case FILE_STATUS: if (file != null && file.id == b.getInt()) drop(); break;
            default:
        }
    }

    static void tellTurn() { if (turned >= 0) say(TURNED, words(turned)); }

    // ---- What Android does not publish ----

    static Object service(String name, String kind) throws Exception {
        Object binder = Class.forName("android.os.ServiceManager").getMethod("getService", String.class).invoke(null, name);
        return Class.forName(kind + "$Stub").getMethod("asInterface", IBinder.class).invoke(null, binder);
    }

    /** Gives each argument to the first place of its kind. The first text left over is who asks, and the numbers left over are 0: this user, this screen. */
    static Object call(Object of, String name, Object... given) throws Exception {
        Method best = null;
        for (Method m : of.getClass().getMethods()) if (m.getName().equals(name) && (best == null || m.getParameterTypes().length > best.getParameterTypes().length)) best = m;
        if (best == null) throw new NoSuchMethodException(name);
        Class<?>[] kinds = best.getParameterTypes();
        Object[] a = new Object[kinds.length];
        boolean[] used = new boolean[given.length];
        boolean asked = false;
        for (int i = 0; i < kinds.length; i++) {
            for (int k = 0; k < given.length && a[i] == null; k++) if (!used[k] && kinds[i].isInstance(given[k])) { a[i] = given[k]; used[k] = true; }
            if (a[i] != null) continue;
            if (kinds[i] == int.class) a[i] = Integer.valueOf(0);
            else if (kinds[i] == boolean.class) a[i] = Boolean.FALSE;
            else if (kinds[i] == String.class && !asked) { a[i] = SHELL; asked = true; }
        }
        best.setAccessible(true);
        try { return best.invoke(of, a); } catch (InvocationTargetException e) {
            if (e.getCause() instanceof Exception) throw (Exception) e.getCause();
            throw e;
        }
    }

    static String run(String... command) throws Exception {
        List<String> all = new ArrayList<String>();
        for (String c : command) if (c.length() > 0) all.add(c);
        Process p = new ProcessBuilder(all).redirectErrorStream(true).start();
        p.getOutputStream().close();
        ByteArrayOutputStream said = new ByteArrayOutputStream();
        byte[] b = new byte[4096];
        InputStream in = p.getInputStream();
        for (int n; (n = in.read(b)) > 0; ) if (said.size() < 65536) said.write(b, 0, n);
        p.waitFor();
        return said.toString("UTF-8");
    }

    // ---- Clipboard ----

    static Object clipboard() throws Exception { return service("clipboard", "android.content.IClipboard"); }

    static ClipData clip() throws Exception { return (ClipData) call(clipboard(), "getPrimaryClip"); }

    static String pasted() throws Exception {
        ClipData c = clip();
        if (c == null || c.getItemCount() == 0) return null;
        CharSequence t = c.getItemAt(0).getText();
        if (t == null) return null;
        String s = t.toString();
        return s.length() > MOST / 4 ? s.substring(0, MOST / 4) : s;
    }

    /** With our name, and without the sign that Android puts over the screen for what is copied. */
    static void copy(String text) throws Exception {
        ClipData c = ClipData.newPlainText(OURS, text);
        PersistableBundle quiet = new PersistableBundle();
        quiet.putBoolean("com.android.systemui.SUPPRESS_CLIPBOARD_OVERLAY", true);
        c.getDescription().setExtras(quiet);
        call(clipboard(), "setPrimaryClip", c);
    }

    static void copied() {
        try {
            ClipData c = clip();
            // What came from outside is not news there. The same text copied here again is.
            if (c != null && !OURS.equals(String.valueOf(c.getDescription().getLabel())) && pasted() != null) say(GRAB, words(0, TEXT));
        } catch (Throwable e) { trouble(e); }
    }

    // ---- Keys ----

    static KeyCharacterMap map;

    static Object input;
    static Method inject;

    /** With `wait` it comes back when it is done, so that what goes behind does not get there before. */
    static void inject(InputEvent e, boolean wait) throws Exception {
        if (inject == null) known();
        inject.invoke(input, e, Integer.valueOf(wait ? 2 : 0));
    }

    static void key(KeyEvent e) throws Exception {
        e.setSource(0x101);
        inject(e, true);
    }

    static void known() throws Exception {
        try { input = Class.forName("android.hardware.input.InputManagerGlobal").getMethod("getInstance").invoke(null); }
        catch (ClassNotFoundException old) { input = Class.forName("android.hardware.input.InputManager").getMethod("getInstance").invoke(null); }
        inject = input.getClass().getMethod("injectInputEvent", Class.forName("android.view.InputEvent"), int.class);
    }

    static void press(int code) throws Exception {
        long now = SystemClock.uptimeMillis();
        key(new KeyEvent(now, now, 0, code, 0, 0, -1, 0, 0));
        key(new KeyEvent(now, SystemClock.uptimeMillis(), 1, code, 0, 0, -1, 0, 0));
    }

    /** With keys what a keyboard has, and the rest as somebody who pastes it. */
    static void write(String text) throws Exception {
        if (map == null) map = KeyCharacterMap.load(-1);
        // Its keyboard writes an accent before its letter: with these no clipboard is needed.
        StringBuilder strokes = new StringBuilder();
        for (int i = 0; i < text.length(); i++) {
            String two = Normalizer.normalize(text.substring(i, i + 1), Normalizer.Form.NFD);
            if (two.length() == 2 && "\u0300\u0301\u0302\u0303\u0308".indexOf(two.charAt(1)) >= 0) strokes.append(two.charAt(1)).append(two.charAt(0));
            else strokes.append(text.charAt(i));
        }
        KeyEvent[] all = text.length() > 200 ? null : map.getEvents(strokes.toString().toCharArray());
        if (all != null) {
            // The first key after a finger may only be taken for the end of touching, and an accent would be lost: that one is of no letter.
            if (touched) { touched = false; press(59); Thread.sleep(60); }
            for (int i = 0; i < all.length; i++) {
                KeyEvent k = all[i];
                long now = SystemClock.uptimeMillis();
                key(new KeyEvent(now, now, k.getAction(), k.getKeyCode(), 0, k.getMetaState(), -1, 0, 0));
            }
            return;
        }
        String before = pasted();
        copy(text);
        press(279);
        // Whoever pastes reads it when its turn comes.
        Thread.sleep(250);
        if (before != null) copy(before);
    }

    // ---- Fingers ----

    /** Those that are on the screen: which one, and where. */
    static final List<float[]> fingers = new ArrayList<float[]>();
    static long since, at;
    static volatile boolean touched;

    static final long NONE = Long.MAX_VALUE;
    static long least = NONE, from, heard;

    /**
     * When something was, of which Oxhive says the moment in its own clock. What was held on the way here comes together, and with the
     * moment in which it comes, the speed of a finger would be another one, even to the other side. Never in the future, nor before the last one.
     * It is explained and tried in src/screen/pace.rs, which does the same for what comes from the browser.
     */
    static long moment(long said) {
        long now = SystemClock.uptimeMillis(), way = now - said;
        if (fingers.isEmpty()) {
            long before = least == NONE ? way : least + (now - heard >> 12);
            least = NONE;
            from = Math.max(way - 2000, Math.min(way, before));
        }
        least = Math.min(least, way);
        from = Math.min(from, way);
        heard = now;
        return Math.max(at, Math.max(now - 2000, said + from));
    }

    /** All of them each time, in parts of 65536 of the screen as it is seen. Those that are missing have left. Without any, not even how many, it is only the clock. */
    static void touch(ByteBuffer b) throws Exception {
        long when = moment(b.getLong());
        if (!b.hasRemaining()) return;
        at = when;
        touched = true;
        float[] all = size();
        float w = all[0], h = all[1];
        List<float[]> now = new ArrayList<float[]>();
        for (int n = Math.min(10, b.get() & 255); n > 0; n--) now.add(new float[] { b.get() & 255, (b.getShort() & 65535) * w / 65536, (b.getShort() & 65535) * h / 65536 });
        boolean moved = false;
        for (int i = fingers.size() - 1; i >= 0; i--) {
            float[] to = of(now, fingers.get(i)[0]);
            if (to == null) {
                act(fingers.size() == 1 ? 1 : 6 | i << 8);
                fingers.remove(i);
            } else if (to[1] != fingers.get(i)[1] || to[2] != fingers.get(i)[2]) {
                fingers.set(i, to);
                moved = true;
            }
        }
        if (moved) act(2);
        for (float[] f : now) {
            if (of(fingers, f[0]) != null) continue;
            if (fingers.isEmpty()) since = at;
            fingers.add(f);
            act(fingers.size() == 1 ? 0 : 5 | fingers.size() - 1 << 8);
        }
    }

    /** As it is seen. */
    static float[] size() throws Exception {
        Point size = new Point();
        call(service("window", "android.view.IWindowManager"), "getBaseDisplaySize", size);
        return turned % 2 == 1 ? new float[] { size.y, size.x } : new float[] { size.x, size.y };
    }

    static final Object WHEEL = new Object();
    /** Where the wheel is, and how much of it is still to be told. */
    static float wheelX, wheelY, right, up;
    static boolean rolling;

    /**
     * The wheel of a mouse that is there: where, and how much to the right and up, in parts of 256 of a notch.
     * Most lists jump as much as they are told, so each notch is told little by little. What goes by pages takes each time for one: that is told whole.
     */
    static void scroll(ByteBuffer b) throws Exception {
        float[] all = size();
        synchronized (WHEEL) {
            wheelX = (b.getShort() & 65535) * all[0] / 65536;
            wheelY = (b.getShort() & 65535) * all[1] / 65536;
            right += b.getShort() / 256f;
            up += b.getShort() / 256f;
            if (rolling) return;
            rolling = true;
        }
        final boolean whole = pages();
        new Thread() {
            public void run() {
                for (;;) {
                    float x, y, r, u;
                    synchronized (WHEEL) {
                        r = whole ? right : part(right);
                        u = whole ? up : part(up);
                        right -= r;
                        up -= u;
                        x = wheelX;
                        y = wheelY;
                        if (r == 0 && u == 0) { rolling = false; return; }
                    }
                    try { roll(x, y, r, u); Thread.sleep(16); } catch (Throwable e) { trouble(e); }
                }
            }
        }.start();
    }

    static float part(float left) { return Math.abs(left) <= 0.08f ? left : left * 0.3f; }

    /** Whether what is in front is where its applications are opened from, or the recent ones. */
    static boolean pages() {
        try {
            Object all = Class.forName("android.app.ActivityTaskManager").getMethod("getService").invoke(null);
            Object front = Class.forName("android.app.IActivityTaskManager").getMethod("getFocusedRootTaskInfo").invoke(all);
            int kind = front.getClass().getField("topActivityType").getInt(front);
            return kind == 2 || kind == 3;
        } catch (Throwable e) { return false; }
    }

    static void roll(float x, float y, float right, float up) throws Exception {
        MotionEvent.PointerProperties who = new MotionEvent.PointerProperties();
        who.id = 0;
        who.toolType = 3;
        MotionEvent.PointerCoords where = new MotionEvent.PointerCoords();
        where.x = x;
        where.y = y;
        where.setAxisValue(10, right);
        where.setAxisValue(9, up);
        long now = SystemClock.uptimeMillis();
        inject(MotionEvent.obtain(now, now, 8, 1, new MotionEvent.PointerProperties[] { who }, new MotionEvent.PointerCoords[] { where }, 0, 0, 1, 1, 0, 0, 0x2002, 0), false);
    }

    static float[] of(List<float[]> all, float id) {
        for (float[] f : all) if (f[0] == id) return f;
        return null;
    }

    static void act(int action) throws Exception {
        int n = fingers.size();
        MotionEvent.PointerProperties[] who = new MotionEvent.PointerProperties[n];
        MotionEvent.PointerCoords[] where = new MotionEvent.PointerCoords[n];
        for (int i = 0; i < n; i++) {
            who[i] = new MotionEvent.PointerProperties();
            who[i].id = (int) fingers.get(i)[0];
            who[i].toolType = 1;
            where[i] = new MotionEvent.PointerCoords();
            where[i].x = fingers.get(i)[1];
            where[i].y = fingers.get(i)[2];
            where[i].pressure = where[i].size = 1;
        }
        inject(MotionEvent.obtain(since, at, action, n, who, where, 0, 0, 1, 1, 0, 0, 0x1002, 0), false);
    }

    // ---- Files ----

    static final class Coming {
        int id;
        long size, got;
        String name;
        File to;
        FileOutputStream out;
        boolean app;
    }

    static Coming file;

    static final File DOWNLOADS = new File("/sdcard/Download");

    /** The last ones of its downloads: size, name. */
    static void files() throws IOException {
        File[] all = DOWNLOADS.listFiles();
        List<File> there = new ArrayList<File>();
        if (all != null) for (File f : all) if (f.isFile() && f.getName().indexOf('\n') < 0) there.add(f);
        final java.util.Map<File, Long> when = new java.util.HashMap<File, Long>();
        for (File f : there) when.put(f, Long.valueOf(f.lastModified()));
        java.util.Collections.sort(there, new java.util.Comparator<File>() {
            public int compare(File a, File b) { return when.get(b).compareTo(when.get(a)); }
        });
        StringBuilder said = new StringBuilder();
        for (int i = 0; i < there.size() && i < 200; i++) said.append(there.get(i).length()).append(' ').append(there.get(i).getName()).append('\n');
        say(THERE, said.toString().getBytes("UTF-8"));
    }

    /** A piece of one of them, from there: how long it is now, where it begins and what it has. Without anything if there is no such file. */
    static void give(long at, String name) throws IOException {
        byte[] b = new byte[0];
        long size = -1;
        File f = new File(DOWNLOADS, name);
        if (name.length() > 0 && name.indexOf('/') < 0 && f.isFile()) {
            java.io.RandomAccessFile r = new java.io.RandomAccessFile(f, "r");
            try {
                size = r.length();
                b = new byte[(int) Math.max(0, Math.min(65536, size - at))];
                r.seek(at);
                r.readFully(b);
            } finally { r.close(); }
        }
        say(HERE, join(ByteBuffer.allocate(16).order(ByteOrder.LITTLE_ENDIAN).putLong(size).putLong(at).array(), b));
    }

    static void drop() {
        Coming f = file;
        file = null;
        if (f == null) return;
        try { f.out.close(); } catch (IOException e) { trouble(e); }
        f.to.delete();
    }

    static void begin(int id, String said) {
        drop();
        Coming f = new Coming();
        f.id = id;
        String[] lines = said.split("\n");
        for (int i = 0; i < lines.length; i++) {
            if (lines[i].startsWith("name=")) f.name = lines[i].substring(5);
            if (lines[i].startsWith("size=")) f.size = Long.parseLong(lines[i].substring(5).trim());
        }
        if (f.name == null || f.name.indexOf('/') >= 0) { say(FILE_STATUS, words(id, 2)); return; }
        f.app = f.name.toLowerCase().endsWith(".apk");
        File folder = f.app ? new File("/data/local/tmp") : DOWNLOADS;
        f.to = f.app ? new File(folder, "oxhive.apk") : free(folder, f.name);
        if (folder.getUsableSpace() < f.size * (f.app ? 3 : 1) + (64 << 20)) { say(FILE_STATUS, words(id, 4)); return; }
        try { f.out = new FileOutputStream(f.to); } catch (IOException e) { trouble(e); say(FILE_STATUS, words(id, 2)); return; }
        file = f;
        say(FILE_STATUS, words(id, 0));
        if (f.size == 0) done(f);
    }

    /** Nothing that was there is written over. */
    static File free(File folder, String name) {
        File f = new File(folder, name);
        int dot = name.lastIndexOf('.');
        for (int n = 1; f.exists(); n++) f = new File(folder, dot > 0 ? name.substring(0, dot) + " (" + n + ")" + name.substring(dot) : name + " (" + n + ")");
        return f;
    }

    static void more(int id, byte[] b, int at) {
        Coming f = file;
        if (f == null || f.id != id) return;
        try { f.out.write(b, at, b.length - at); } catch (IOException e) { trouble(e); drop(); say(FILE_STATUS, words(id, 2)); return; }
        f.got += b.length - at;
        if (f.got >= f.size) done(f);
    }

    static void done(final Coming f) {
        file = null;
        try { f.out.close(); } catch (IOException e) { trouble(e); say(FILE_STATUS, words(f.id, 2)); return; }
        if (!f.app) { say(FILE_STATUS, words(f.id, 3)); return; }
        // It may take a minute, and the buttons go on meanwhile.
        new Thread("installs") {
            public void run() {
                int how = 101;
                try {
                    String said = Phone.run("pm", "install", "-r", f.to.getPath());
                    System.err.println(said);
                    if (said.contains("Success")) how = 3;
                    else if (said.contains("NO_MATCHING_ABIS")) how = 100;
                    else if (said.contains("DOWNGRADE")) how = 102;
                    else if (said.contains("UPDATE_INCOMPATIBLE") || said.contains("SIGNATURE")) how = 103;
                    else if (said.contains("OLDER_SDK")) how = 104;
                    else if (said.contains("MISSING_SPLIT")) how = 105;
                    else if (said.contains("INSUFFICIENT_STORAGE")) how = 4;
                } catch (Throwable e) { trouble(e); }
                f.to.delete();
                say(FILE_STATUS, words(f.id, how));
            }
        }.start();
    }
}
