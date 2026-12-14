package dev.flui.platform;

import android.util.Log;

import java.lang.ref.PhantomReference;
import java.lang.ref.ReferenceQueue;
import java.lang.reflect.InvocationHandler;
import java.lang.reflect.Method;
import java.util.HashSet;
import java.util.Set;

/**
 * The handler of a {@code java.lang.reflect.Proxy} for platform interfaces the native library
 * registers with Android from Rust (ADR-0255, ADR-0377).
 *
 * <p>The native library constructs every instance through JNI with a leaked reference handle and
 * binds {@link #called} and {@link #released} after checking {@link FluiHost#PROTOCOL}. Interface
 * calls reach {@link #called} with the method's name; {@code Object} methods are answered here so
 * framework registries that compare callbacks by identity or equality match the proxy instance.
 * When the callback becomes unreachable, a daemon thread drains its phantom reference and returns
 * the handle through {@link #released}.
 */
public final class FluiCallback implements InvocationHandler {
    private static final String TAG = "FluiCallback";

    /** Where collected callbacks' phantom references arrive. */
    private static final ReferenceQueue<FluiCallback> COLLECTED = new ReferenceQueue<>();

    /** References not yet enqueued, kept reachable until they are; guarded by itself. */
    private static final Set<Release> PENDING = new HashSet<>();

    /** The thread that releases collected handles; started with the first callback. */
    private static Thread releaser;

    private final long handle;

    FluiCallback(long handle) {
        this.handle = handle;
        track(this, handle);
    }

    /** The handle of a callback, reachable only through its phantom reference. */
    private static final class Release extends PhantomReference<FluiCallback> {
        final long handle;

        Release(FluiCallback callback, long handle) {
            super(callback, COLLECTED);
            this.handle = handle;
        }
    }

    /** Releases each collected callback's handle for as long as the process lives. */
    private static final class Releaser implements Runnable {
        @Override
        public void run() {
            while (true) {
                Release release;
                try {
                    release = (Release) COLLECTED.remove();
                } catch (InterruptedException interrupted) {
                    return;
                }
                synchronized (PENDING) {
                    PENDING.remove(release);
                }
                try {
                    released(release.handle);
                } catch (Throwable thrown) {
                    Log.w(TAG, "a callback's handle was not released", thrown);
                }
            }
        }
    }

    private static void track(FluiCallback callback, long handle) {
        synchronized (PENDING) {
            if (releaser == null || !releaser.isAlive()) {
                Thread next = new Thread(new Releaser(), "flui-platform-callback-release");
                next.setDaemon(true);
                next.start();
                releaser = next;
            }
            PENDING.add(new Release(callback, handle));
        }
    }

    @Override
    public Object invoke(Object proxy, Method method, Object[] args) {
        if (method.getDeclaringClass() == Object.class) {
            switch (method.getName()) {
                case "hashCode":
                    return System.identityHashCode(proxy);
                case "equals":
                    return args != null && args.length > 0 && proxy == args[0];
                default:
                    return "FluiCallback@" + Long.toHexString(handle);
            }
        }
        int argument = 0;
        if (args != null && args.length > 1 && args[1] instanceof Integer) {
            argument = (Integer) args[1];
        }
        called(handle, method.getName(), argument);
        return null;
    }

    /**
     * The interface method {@code method} was called on the proxy of {@code handle}.
     *
     * <p>An instance method, so the call holds this callback, and with it {@code handle}, for as
     * long as the native code runs: a static call would leave nothing referring to this callback
     * once {@code handle} is read, and the collector could release the handle mid-call.
     */
    private native void called(long handle, String method, int argument);

    /** The callback holding {@code handle} was collected and will not be called again. */
    private static native void released(long handle);
}
