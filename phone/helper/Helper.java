// SPDX-License-Identifier: GPL-3.0-or-later
// The audio policy and streaming method follow NectarLink's AppCallAudio
// (https://github.com/thtbee/nectarlink, GPL-3.0-or-later).
//
// EQcall's helper on the phone, run by the PC with app_process as the shell
// user. A socket named "eqcall" (reached with `adb forward`) carries the party
// app's voice out and the PC's microphone in, both 16 kHz mono 16-bit. It ends
// when the PC closes the socket, and Android drops the audio policy with it.
import android.app.Application;
import android.app.Instrumentation;
import android.content.AttributionSource;
import android.content.Context;
import android.content.ContextWrapper;
import android.content.pm.ApplicationInfo;
import android.media.AudioAttributes;
import android.media.AudioFormat;
import android.media.AudioManager;
import android.media.AudioRecord;
import android.media.AudioTrack;
import android.media.MediaRecorder;
import android.net.LocalServerSocket;
import android.net.LocalSocket;
import android.os.Looper;
import android.os.Process;

import java.io.InputStream;
import java.io.OutputStream;
import java.lang.reflect.Constructor;
import java.lang.reflect.Field;
import java.lang.reflect.Method;

public final class Helper {
    private static final int RATE = 16000;
    private static final int CHUNK = RATE / 50 * 2; // 20 ms

    private static final int RULE_MATCH_ATTRIBUTE_USAGE = 0x1;
    private static final int RULE_MATCH_ATTRIBUTE_CAPTURE_PRESET = 0x2;
    private static final int RULE_MATCH_UID = 0x4;
    private static final int MIX_ROLE_PLAYERS = 0;
    private static final int MIX_ROLE_INJECTOR = 1;
    private static final int ROUTE_LOOP_BACK = 0x2;

    private static final class Shell extends ContextWrapper {
        Shell(Context base) { super(base); }
        @Override public String getPackageName() { return "com.android.shell"; }
        @Override public String getOpPackageName() { return "com.android.shell"; }
        @Override public Context getApplicationContext() { return this; }
        @Override public AttributionSource getAttributionSource() {
            return new AttributionSource.Builder(Process.SHELL_UID).setPackageName("com.android.shell").build();
        }
    }

    /** A context for a bare app_process, the way scrcpy makes one. */
    private static Context shellContext() throws Exception {
        Looper.prepareMainLooper();
        Class<?> threadClass = Class.forName("android.app.ActivityThread");
        Constructor<?> constructor = threadClass.getDeclaredConstructor();
        constructor.setAccessible(true);
        Object thread = constructor.newInstance();
        set(threadClass, null, "sCurrentActivityThread", thread);
        set(threadClass, thread, "mSystemThread", true);

        Class<?> bindClass = Class.forName("android.app.ActivityThread$AppBindData");
        Constructor<?> bindConstructor = bindClass.getDeclaredConstructor();
        bindConstructor.setAccessible(true);
        Object bind = bindConstructor.newInstance();
        ApplicationInfo info = new ApplicationInfo();
        info.packageName = "com.android.shell";
        set(bindClass, bind, "appInfo", info);
        set(threadClass, thread, "mBoundApplication", bind);

        // Samsung reads the configuration while making the system context.
        Constructor<?> configuration = Class.forName("android.app.ConfigurationController")
                .getDeclaredConstructor(Class.forName("android.app.ActivityThreadInternal"));
        configuration.setAccessible(true);
        set(threadClass, thread, "mConfigurationController", configuration.newInstance(thread));

        Method systemContext = threadClass.getDeclaredMethod("getSystemContext");
        Context context = new Shell((Context) systemContext.invoke(thread));
        Application app = Instrumentation.newApplication(Application.class, context);
        set(threadClass, thread, "mInitialApplication", app);
        return context;
    }

    private static void set(Class<?> type, Object target, String name, Object value) throws Exception {
        Field field = type.getDeclaredField(name);
        field.setAccessible(true);
        field.set(target, value);
    }

    private static Object call(Object target, String type, String name, Class<?>[] types, Object... args)
            throws Exception {
        Method method = Class.forName(type).getDeclaredMethod(name, types);
        method.setAccessible(true);
        return method.invoke(target, args);
    }

    /** One mix of an audio policy, matching the app's uid. */
    private static Object mix(int uid, boolean injector, int channels) throws Exception {
        String ruleName = "android.media.audiopolicy.AudioMixingRule$Builder";
        Object rule = Class.forName(ruleName).getConstructor().newInstance();
        AudioAttributes.Builder attributes = new AudioAttributes.Builder();
        if (injector) {
            call(attributes, "android.media.AudioAttributes$Builder", "setCapturePreset",
                    new Class<?>[] {int.class}, MediaRecorder.AudioSource.VOICE_COMMUNICATION);
        } else {
            attributes.setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION);
        }
        call(rule, ruleName, "addRule", new Class<?>[] {AudioAttributes.class, int.class}, attributes.build(),
                injector ? RULE_MATCH_ATTRIBUTE_CAPTURE_PRESET : RULE_MATCH_ATTRIBUTE_USAGE);
        call(rule, ruleName, "setTargetMixRole", new Class<?>[] {int.class},
                injector ? MIX_ROLE_INJECTOR : MIX_ROLE_PLAYERS);
        call(rule, ruleName, "addMixRule", new Class<?>[] {int.class, Object.class}, RULE_MATCH_UID, uid);
        if (!injector) {
            call(rule, ruleName, "voiceCommunicationCaptureAllowed", new Class<?>[] {boolean.class}, true);
        }
        Object built = call(rule, ruleName, "build", new Class<?>[] {});

        String mixName = "android.media.audiopolicy.AudioMix$Builder";
        Object mix = Class.forName(mixName)
                .getConstructor(Class.forName("android.media.audiopolicy.AudioMixingRule"))
                .newInstance(built);
        AudioFormat format = new AudioFormat.Builder()
                .setSampleRate(RATE)
                .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                .setChannelMask(channels)
                .build();
        call(mix, mixName, "setFormat", new Class<?>[] {AudioFormat.class}, format);
        call(mix, mixName, "setRouteFlags", new Class<?>[] {int.class}, ROUTE_LOOP_BACK);
        return call(mix, mixName, "build", new Class<?>[] {});
    }

    public static void main(String[] args) throws Exception {
        int uid = Integer.parseInt(args[0]);
        Context context = shellContext();

        // Gives up if the PC never connects.
        Thread giveUp = new Thread(() -> {
            try {
                Thread.sleep(15_000);
            } catch (InterruptedException connected) {
                return;
            }
            System.exit(2);
        });
        giveUp.setDaemon(true);
        giveUp.start();
        LocalSocket client = new LocalServerSocket("eqcall").accept();
        giveUp.interrupt();

        Object hear = mix(uid, false, AudioFormat.CHANNEL_OUT_MONO);
        Object talk = mix(uid, true, AudioFormat.CHANNEL_OUT_MONO);

        String builderName = "android.media.audiopolicy.AudioPolicy$Builder";
        Object builder = Class.forName(builderName).getConstructor(Context.class).newInstance(context);
        Class<?> mixClass = Class.forName("android.media.audiopolicy.AudioMix");
        call(builder, builderName, "addMix", new Class<?>[] {mixClass}, hear);
        call(builder, builderName, "addMix", new Class<?>[] {mixClass}, talk);
        Object policy = call(builder, builderName, "build", new Class<?>[] {});

        Class<?> policyClass = Class.forName("android.media.audiopolicy.AudioPolicy");
        Method register = AudioManager.class.getDeclaredMethod("registerAudioPolicyStatic", policyClass);
        register.setAccessible(true);
        int result = (int) register.invoke(null, policy);
        System.err.println("policy registered: " + result);
        if (result != 0) {
            System.exit(1);
        }

        AudioRecord record = (AudioRecord) call(policy, "android.media.audiopolicy.AudioPolicy",
                "createAudioRecordSink", new Class<?>[] {mixClass}, hear);
        AudioTrack track = (AudioTrack) call(policy, "android.media.audiopolicy.AudioPolicy",
                "createAudioTrackSource", new Class<?>[] {mixClass}, talk);
        record.startRecording();
        track.play();
        System.err.println("running: record=" + record.getRecordingState() + " track=" + track.getPlayState());

        Thread mic = new Thread(() -> {
            byte[] buffer = new byte[CHUNK];
            int kept = 0; // a read can end between the two bytes of a sample
            try (InputStream in = client.getInputStream()) {
                int read;
                while ((read = in.read(buffer, kept, buffer.length - kept)) > 0) {
                    int total = kept + read;
                    int whole = total - total % 2;
                    // Never waits, so our voice stays near live.
                    if (track.write(buffer, 0, whole, AudioTrack.WRITE_NON_BLOCKING) < 0) {
                        break;
                    }
                    kept = total - whole;
                    if (kept > 0) {
                        buffer[0] = buffer[whole];
                    }
                }
            } catch (Exception e) {
                System.err.println("mic stopped: " + e);
            }
            System.exit(0); // the PC left: the call's sound goes back to the phone
        });
        mic.setDaemon(true);
        mic.start();

        byte[] buffer = new byte[CHUNK];
        try (OutputStream out = client.getOutputStream()) {
            int read;
            while ((read = record.read(buffer, 0, buffer.length)) > 0) {
                out.write(buffer, 0, read);
            }
        }
        System.err.println("capture ended");
        System.exit(0);
    }
}
