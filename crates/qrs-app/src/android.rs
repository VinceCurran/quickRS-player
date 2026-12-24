//! The Android start: `android_main` is what the NativeActivity calls.
//!
//! Everything quickRS keeps (settings, scores, keys.json) lives in the app's external files folder,
//! `/sdcard/Android/data/<package>/files`, and a `songs` folder inside it is read for psarcs and feedpaks.
//! Copy songs and keys.json there over USB or with `adb push`, or bring them in with the library's "Add a tab or song"
//! (the system's file picker). A tab's PDF or picture can also be shared to quickRS from another app, or opened with it.
//!
//! What's shared starts a second activity in this process. It never shows quickRS: it copies the file into the `inbox`
//! folder, brings the first one forward (or starts it) and ends. The Java for that and for the picker is in
//! android/inbox, built into the program as a dex.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Once, OnceLock};
use std::time::Duration;

use eframe::egui;
use jni::objects::{GlobalRef, JClass, JObject, JValue};
use jni::{JNIEnv, JavaVM};
use winit::platform::android::activity::AndroidApp;

const MIC: &str = "android.permission.RECORD_AUDIO";
static MIC_GRANTED: AtomicBool = AtomicBool::new(false);

/// True once, on the first frame after the microphone permission was granted (the audio then opens again).
pub fn mic_just_granted() -> bool {
    MIC_GRANTED.swap(false, Ordering::Relaxed)
}

/// Whether the activity holds `perm` (Activity.checkSelfPermission).
fn has_permission(vm: &JavaVM, activity: &JObject, perm: &str) -> jni::errors::Result<bool> {
    let mut env = vm.attach_current_thread()?;
    let p = env.new_string(perm)?;
    let r = env
        .call_method(activity, "checkSelfPermission", "(Ljava/lang/String;)I", &[JValue::Object(&p)])?
        .i()?;
    Ok(r == 0) // PackageManager.PERMISSION_GRANTED
}

/// The guitar input needs RECORD_AUDIO, a runtime permission: ask for it (the system's dialog) when it isn't held,
/// then watch for the answer and flag it so the app opens its input again.
fn ask_for_microphone(app: &AndroidApp) {
    let (vm_ptr, act_ptr) = (app.vm_as_ptr() as usize, app.activity_as_ptr() as usize);
    std::thread::spawn(move || {
        let result = (|| -> jni::errors::Result<()> {
            // SAFETY: the VM and the activity outlive the app's threads
            let vm = unsafe { JavaVM::from_raw(vm_ptr as *mut jni::sys::JavaVM)? };
            let activity = unsafe { JObject::from_raw(act_ptr as jni::sys::jobject) };
            if has_permission(&vm, &activity, MIC)? {
                return Ok(());
            }
            {
                let mut env = vm.attach_current_thread()?;
                let p = env.new_string(MIC)?;
                let arr = env.new_object_array(1, "java/lang/String", &p)?;
                env.call_method(
                    &activity,
                    "requestPermissions",
                    "([Ljava/lang/String;I)V",
                    &[JValue::Object(&arr), JValue::Int(1)],
                )?;
            }
            log::info!("asked for the microphone");
            // the answer arrives in onRequestPermissionsResult, which NativeActivity doesn't pass on: poll
            for _ in 0..600 {
                std::thread::sleep(Duration::from_millis(500));
                if has_permission(&vm, &activity, MIC)? {
                    log::info!("microphone granted");
                    MIC_GRANTED.store(true, Ordering::Relaxed);
                    return Ok(());
                }
            }
            Ok(())
        })();
        if let Err(e) = result {
            log::warn!("microphone permission: {e}");
        }
    });
}

/// android/inbox/Inbox.java, made by its build.sh.
static INBOX_DEX: &[u8] = include_bytes!("../../../android/inbox/inbox.dex");
/// The activity that shows quickRS.
static MAIN: OnceLock<AndroidApp> = OnceLock::new();
static RUNNING: AtomicBool = AtomicBool::new(false);
/// Something is in the inbox.
static ARRIVED: AtomicBool = AtomicBool::new(false);

/// Loads the Inbox class (once) and calls `f` with it and the app's activity.
fn with_inbox<T>(
    app: &AndroidApp,
    f: impl FnOnce(&mut JNIEnv, &JClass, &JObject) -> jni::errors::Result<T>,
) -> jni::errors::Result<T> {
    static CLASS: OnceLock<GlobalRef> = OnceLock::new();
    // SAFETY: the VM outlives the app, and the activity this AndroidApp
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr() as *mut jni::sys::JavaVM)? };
    let activity = unsafe { JObject::from_raw(app.activity_as_ptr() as jni::sys::jobject) };
    let mut env = vm.attach_current_thread()?;
    let go = || {
        let class = match CLASS.get() {
            Some(c) => c.clone(),
            None => {
                // SAFETY: a static, and the loader only reads it
                let dex =
                    unsafe { env.new_direct_byte_buffer(INBOX_DEX.as_ptr() as *mut u8, INBOX_DEX.len())? };
                let parent = env
                    .call_method(&activity, "getClassLoader", "()Ljava/lang/ClassLoader;", &[])?
                    .l()?;
                let loader = env.new_object(
                    "dalvik/system/InMemoryDexClassLoader",
                    "(Ljava/nio/ByteBuffer;Ljava/lang/ClassLoader;)V",
                    &[JValue::Object(&dex), JValue::Object(&parent)],
                )?;
                let name = env.new_string("io.github.quickrs.Inbox")?;
                let class = env
                    .call_method(
                        &loader,
                        "loadClass",
                        "(Ljava/lang/String;)Ljava/lang/Class;",
                        &[JValue::Object(&name)],
                    )?
                    .l()?;
                let class = env.new_global_ref(class)?;
                CLASS.get_or_init(|| class).clone()
            }
        };
        let class = JClass::from(env.new_local_ref(class.as_obj())?);
        f(&mut env, &class, &activity)
    };
    let r = go();
    if r.is_err() && env.exception_check().unwrap_or(false) {
        // (into the log; a call with one waiting would end the app)
        let _ = env.exception_describe();
        let _ = env.exception_clear();
    }
    r
}

/// Whether this activity was started to hand a file over, not to show quickRS.
fn is_share(app: &AndroidApp) -> bool {
    let sig = "(Landroid/app/Activity;)Z";
    with_inbox(app, |env, class, activity| {
        env.call_static_method(class, "isShare", sig, &[JValue::Object(activity)])?
            .z()
    })
    .unwrap_or_else(|e| {
        log::warn!("what started quickRS can't be read: {e}");
        false
    })
}

/// Copies what was shared into the inbox and brings quickRS forward, answering the system meanwhile.
fn take_share(app: &AndroidApp, inbox: PathBuf) {
    let copier = {
        let app = app.clone();
        std::thread::spawn(move || {
            let r = with_inbox(&app, |env, class, activity| {
                let dir = env.new_string(inbox.to_string_lossy())?;
                env.call_static_method(
                    class,
                    "take",
                    "(Landroid/app/Activity;Ljava/lang/String;Z)V",
                    &[
                        JValue::Object(activity),
                        JValue::Object(&dir),
                        JValue::Bool(RUNNING.load(Ordering::Acquire).into()),
                    ],
                )?;
                Ok(())
            });
            if let Err(e) = r {
                log::error!("what was shared can't be taken: {e}");
            }
        })
    };
    while !copier.is_finished() {
        app.poll_events(Some(Duration::from_millis(30)), |_| {});
    }
}

/// The system's file picker; what's picked turns up in `arrived`.
pub fn pick_files() -> Result<(), String> {
    let app = MAIN.get().ok_or("quickRS isn't ready yet")?;
    let inbox = files_dir(app).join("inbox");
    with_inbox(app, |env, class, activity| {
        let dir = env.new_string(inbox.to_string_lossy())?;
        env.call_static_method(
            class,
            "pick",
            "(Landroid/app/Activity;Ljava/lang/String;)V",
            &[JValue::Object(activity), JValue::Object(&dir)],
        )?;
        Ok(())
    })
    .map_err(|e| format!("The file picker can't be opened: {e}"))
}

/// What's whole in the inbox (a file being copied ends in .part).
fn in_inbox(inbox: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(inbox)
        .into_iter()
        .flatten()
        .flatten()
        .map(|f| f.path())
        .filter(|p| p.is_file() && p.extension().is_none_or(|e| e != "part"))
        .collect()
}

/// Files that came in since the last call, moved to the `tabs` folder in `root`, and what went wrong with others. A
/// thread looks for them and wakes the app.
pub fn arrived(ctx: &egui::Context, root: &Path) -> (Vec<PathBuf>, Vec<String>) {
    static WATCH: Once = Once::new();
    let inbox = root.join("inbox");
    WATCH.call_once(|| {
        let (ctx, inbox) = (ctx.clone(), inbox.clone());
        std::thread::spawn(move || {
            loop {
                if !in_inbox(&inbox).is_empty() {
                    ARRIVED.store(true, Ordering::Release);
                    ctx.request_repaint();
                }
                std::thread::sleep(Duration::from_millis(700));
            }
        });
    });
    let (mut files, mut errors) = (Vec::new(), Vec::new());
    if !ARRIVED.swap(false, Ordering::AcqRel) {
        return (files, errors);
    }
    let tabs = root.join("tabs");
    let _ = std::fs::create_dir_all(&tabs);
    for f in in_inbox(&inbox) {
        if f.extension().is_some_and(|e| e == "error") {
            errors.push(std::fs::read_to_string(&f).unwrap_or_default());
            let _ = std::fs::remove_file(&f);
            continue;
        }
        let to = tabs.join(f.file_name().unwrap_or_default());
        match std::fs::rename(&f, &to) {
            Ok(()) => files.push(to),
            Err(e) => {
                errors.push(format!("A file that came in can't be kept: {e}"));
                let _ = std::fs::remove_file(&f);
            }
        }
    }
    (files, errors)
}

/// The app's files folder, where the data and the songs go.
pub fn files_dir(app: &AndroidApp) -> std::path::PathBuf {
    app.external_data_path()
        .or_else(|| app.internal_data_path())
        .unwrap_or_else(|| std::path::PathBuf::from("/data/local/tmp/quickRS"))
}

#[unsafe(no_mangle)]
fn android_main(app: AndroidApp) {
    android_logger::init_once(
        android_logger::Config::default()
            .with_max_level(log::LevelFilter::Info)
            .with_tag("quickRS"),
    );
    let files = files_dir(&app);
    if is_share(&app) {
        return take_share(&app, files.join("inbox"));
    }
    // (one quickRS in a process: a second start of it just ends, and the first is behind it)
    if RUNNING.swap(true, Ordering::AcqRel) {
        log::info!("quickRS is running already");
        return;
    }
    let _ = MAIN.set(app.clone());
    // (the first-time setup offers <data>/songs as the songs folder: Android has no Music folder for quickRS)
    let _ = std::fs::create_dir_all(files.join("songs"));
    // SAFETY: set before any other thread starts
    unsafe { std::env::set_var("QUICKRS_DATA", &files) };
    log::info!("quickRS data in {}", files.display());
    ask_for_microphone(&app);
    crate::applog::mark_start();
    let args = match crate::app::Args::parse(std::iter::empty()) {
        Ok(a) => a,
        Err(e) => {
            log::error!("{e}");
            return;
        }
    };
    let opts = eframe::NativeOptions {
        android_app: Some(app),
        viewport: egui::ViewportBuilder::default().with_title("quickRS"),
        ..Default::default()
    };
    if let Err(e) = crate::run(args, opts) {
        log::error!("quickRS stopped: {e}");
    }
}
