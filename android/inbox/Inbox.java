package io.github.quickrs;

import android.app.Activity;
import android.app.Application;
import android.app.Fragment;
import android.app.FragmentManager;
import android.app.FragmentTransaction;
import android.content.ClipData;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.database.Cursor;
import android.net.Uri;
import android.os.Bundle;
import android.provider.OpenableColumns;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;

/**
 * Files that come into quickRS on Android: shared from another app, or picked in the system's file picker. Each is
 * copied into a folder the app watches (src/android.rs); what goes wrong is put there too, as a .error file.
 *
 * <p>quickRS's activity is the system's NativeActivity, which hands neither a picked file nor a new intent on to native
 * code. A fragment does get what was picked, so this is one. It isn't in the APK's own code (cargo-apk packs none):
 * build.sh makes inbox.dex, which is built into the program and loaded from memory.
 */
public final class Inbox extends Fragment implements Application.ActivityLifecycleCallbacks {
    private static final String TAG = "quickrs-inbox";
    private static final int PICK = 7301;
    private static final long MOST = 512L << 20;

    private String dir;

    public Inbox() {}

    /** Whether this activity was started to hand over a file. */
    public static boolean isShare(Activity a) {
        Intent i = a.getIntent();
        String s = i == null ? null : i.getAction();
        return Intent.ACTION_SEND.equals(s) || Intent.ACTION_SEND_MULTIPLE.equals(s) || Intent.ACTION_VIEW.equals(s);
    }

    /** Copies what was shared into dir, then opens quickRS itself. Not on the UI thread. */
    public static void take(Activity a, String dir, boolean running) {
        Intent i = a.getIntent();
        // (opened again from the recent apps: the file was taken the first time)
        if ((i.getFlags() & Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY) == 0) {
            save(a, files(i), dir);
        }
        // as the launcher starts it: quickRS comes forward when it's running, whichever task it's in
        Intent open = new Intent(Intent.ACTION_MAIN);
        open.addCategory(Intent.CATEGORY_LAUNCHER);
        open.setComponent(new ComponentName(a, a.getClass()));
        open.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        open.addFlags(running ? Intent.FLAG_ACTIVITY_RESET_TASK_IF_NEEDED : Intent.FLAG_ACTIVITY_CLEAR_TASK);
        a.startActivity(open);
    }

    /** Shows the system's file picker; the files picked are copied into dir. */
    public static void pick(final Activity a, final String dir) {
        a.runOnUiThread(new Runnable() {
            @Override
            public void run() {
                try {
                    FragmentManager m = a.getFragmentManager();
                    FragmentTransaction t = m.beginTransaction();
                    Fragment old = m.findFragmentByTag(TAG);
                    if (old != null) {
                        t.remove(old);
                    }
                    Inbox f = new Inbox();
                    f.dir = dir;
                    t.add(f, TAG).commitAllowingStateLoss();
                    m.executePendingTransactions();
                    a.getApplication().registerActivityLifecycleCallbacks(f);
                    Intent i = new Intent(Intent.ACTION_OPEN_DOCUMENT);
                    i.addCategory(Intent.CATEGORY_OPENABLE);
                    i.setType("*/*"); // (song files have no type of their own)
                    i.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true);
                    f.startActivityForResult(i, PICK);
                } catch (RuntimeException e) {
                    error(new File(dir), "The file picker can't be opened: " + e.getMessage());
                }
            }
        });
    }

    @Override
    public void onActivityResult(int request, int result, final Intent data) {
        if (request != PICK) {
            return;
        }
        Activity a = getActivity();
        if (a == null) {
            return;
        }
        final Context c = a.getApplicationContext();
        a.getApplication().unregisterActivityLifecycleCallbacks(this);
        a.getFragmentManager().beginTransaction().remove(this).commitAllowingStateLoss();
        if (result == Activity.RESULT_OK && data != null) {
            final String to = dir;
            new Thread(new Runnable() {
                @Override
                public void run() {
                    save(c, files(data), to);
                }
            }).start();
        }
    }

    /** The files an intent carries, in whichever of its places they are. */
    private static List<Uri> files(Intent i) {
        List<Uri> out = new ArrayList<Uri>();
        ClipData clip = i.getClipData();
        if (clip != null) {
            for (int k = 0; k < clip.getItemCount(); k++) {
                add(out, clip.getItemAt(k).getUri());
            }
        }
        add(out, i.getData());
        if (Intent.ACTION_SEND.equals(i.getAction())) {
            add(out, i.getParcelableExtra(Intent.EXTRA_STREAM));
        } else if (Intent.ACTION_SEND_MULTIPLE.equals(i.getAction())) {
            List<?> all = i.getParcelableArrayListExtra(Intent.EXTRA_STREAM);
            if (all != null) {
                for (Object o : all) {
                    add(out, o);
                }
            }
        }
        return out;
    }

    private static void add(List<Uri> out, Object o) {
        if (o instanceof Uri && !out.contains(o)) {
            out.add((Uri) o);
        }
    }

    private static void save(Context c, List<Uri> files, String dir) {
        File d = new File(dir);
        d.mkdirs();
        if (files.isEmpty()) {
            error(d, "There was no file in what was shared");
        }
        for (Uri u : files) {
            String name = "The file";
            File part = null;
            try {
                // (only what another app hands over, never a path)
                if (!"content".equals(u.getScheme())) {
                    throw new IOException("it isn't a file quickRS may open");
                }
                name = name(c, u);
                part = File.createTempFile("in", ".part", d);
                copy(c, u, part);
                if (!part.renameTo(free(d, name))) {
                    throw new IOException("it can't be saved");
                }
            } catch (IOException | RuntimeException e) {
                if (part != null) {
                    part.delete();
                }
                error(d, name + " can't be opened: " + e.getMessage());
            }
        }
    }

    private static void copy(Context c, Uri u, File to) throws IOException {
        try (InputStream in = c.getContentResolver().openInputStream(u);
                OutputStream out = new FileOutputStream(to)) {
            if (in == null) {
                throw new IOException("it's empty");
            }
            byte[] b = new byte[1 << 16];
            long all = 0;
            for (int n = in.read(b); n >= 0; n = in.read(b)) {
                all += n;
                if (all > MOST) {
                    throw new IOException("it's too big");
                }
                out.write(b, 0, n);
            }
        }
    }

    /** The file's own name, safe to use here, with an ending that says what it is. */
    private static String name(Context c, Uri u) {
        String s = null;
        String[] want = {OpenableColumns.DISPLAY_NAME};
        try (Cursor q = c.getContentResolver().query(u, want, null, null, null)) {
            if (q != null && q.moveToFirst()) {
                s = q.getString(0);
            }
        } catch (RuntimeException e) {
            s = null; // (it can do without a name)
        }
        s = s == null ? "Guitar tab" : s.replaceAll("[\\x00-\\x1f/\\\\:*?\"<>|]+", "-").replaceAll("^[. ]+", "");
        String type = c.getContentResolver().getType(u);
        String end = "application/pdf".equals(type) ? ".pdf"
                : "image/png".equals(type) ? ".png"
                : "image/jpeg".equals(type) ? ".jpg" : "";
        String low = s.toLowerCase(java.util.Locale.ROOT);
        boolean has = low.endsWith(end) || (end.equals(".jpg") && low.endsWith(".jpeg"));
        if (!has) {
            s += end;
        }
        if (s.length() > 120) {
            s = s.substring(0, 60) + s.substring(s.length() - 60);
        }
        return s.isEmpty() ? "Guitar tab" : s;
    }

    /** A file of this name in d, or with a number when there is one. */
    private static File free(File d, String name) {
        File f = new File(d, name);
        int dot = name.lastIndexOf('.');
        String stem = dot > 0 ? name.substring(0, dot) : name;
        String end = dot > 0 ? name.substring(dot) : "";
        for (int k = 2; f.exists(); k++) {
            f = new File(d, stem + " " + k + end);
        }
        return f;
    }

    private static void error(File d, String say) {
        try {
            d.mkdirs();
            File part = File.createTempFile("in", ".part", d);
            try (OutputStream out = new FileOutputStream(part)) {
                out.write(say.getBytes(StandardCharsets.UTF_8));
            }
            part.renameTo(free(d, "in.error"));
        } catch (IOException e) {
            android.util.Log.w("quickRS", say, e);
        }
    }

    /**
     * The system keeps an activity's fragments when it closes the app behind the picker, and would then look for this
     * class in the APK, which hasn't got it: leave them out.
     */
    @Override
    public void onActivitySaveInstanceState(Activity a, Bundle out) {
        out.remove("android:fragments");
    }

    @Override
    public void onActivityCreated(Activity a, Bundle b) {}

    @Override
    public void onActivityStarted(Activity a) {}

    @Override
    public void onActivityResumed(Activity a) {}

    @Override
    public void onActivityPaused(Activity a) {}

    @Override
    public void onActivityStopped(Activity a) {}

    @Override
    public void onActivityDestroyed(Activity a) {}
}
