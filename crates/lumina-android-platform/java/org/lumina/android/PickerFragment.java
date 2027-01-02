package org.lumina.android;

import android.app.Activity;
import android.app.Fragment;
import android.app.FragmentManager;
import android.content.ActivityNotFoundException;
import android.content.ClipData;
import android.content.ContentResolver;
import android.content.Context;
import android.content.Intent;
import android.database.Cursor;
import android.net.Uri;
import android.os.Build;
import android.provider.OpenableColumns;
import android.util.SparseArray;

import java.io.File;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.util.ArrayList;
import java.util.List;

/**
 * Headless {@link Fragment} loaded via {@code InMemoryDexClassLoader} so plain
 * {@code NativeActivity} apps can present Android Storage Access Framework
 * ({@code ACTION_OPEN_DOCUMENT}) and Photo Picker ({@code ACTION_PICK_IMAGES})
 * intents and receive {@code onActivityResult} without Gradle or manifest edits.
 */
@SuppressWarnings("deprecation")
public final class PickerFragment extends Fragment {
    private static final String FRAGMENT_TAG = "org.lumina.android.PickerFragment";
    private static final String ACTION_PICK_IMAGES = "android.provider.action.PICK_IMAGES";
    private static final long MAX_PICKER_FILE_BYTES = 128L * 1024L * 1024L;
    private static final int BASE_REQUEST_CODE = 0x4C50; // "LP"

    private final SparseArray<Long> pendingTokens = new SparseArray<>();
    private int nextRequestOffset = 1;

    private static native void nativeOnSelected(long token, String pathsJoined);
    private static native void nativeOnCancelled(long token);
    private static native void nativeOnUnavailable(long token);

    /**
     * Launches a document or photo picker on the activity's UI thread.
     *
     * @param mimeTypesJoined Newline-separated normalized MIME types.
     */
    public static void launch(
            final Activity activity,
            final long token,
            final boolean isPhoto,
            final String mimeTypesJoined,
            final boolean allowMultiple) {
        if (activity == null || activity.isFinishing() || activity.isDestroyed()) {
            nativeOnUnavailable(token);
            return;
        }
        activity.runOnUiThread(new Runnable() {
            @Override
            public void run() {
                if (activity.isFinishing() || activity.isDestroyed()) {
                    nativeOnUnavailable(token);
                    return;
                }
                try {
                    FragmentManager fm = activity.getFragmentManager();
                    if (fm == null) {
                        nativeOnUnavailable(token);
                        return;
                    }
                    Fragment existing = fm.findFragmentByTag(FRAGMENT_TAG);
                    PickerFragment fragment;
                    if (existing instanceof PickerFragment) {
                        fragment = (PickerFragment) existing;
                    } else {
                        fragment = new PickerFragment();
                        fm.beginTransaction()
                                .add(fragment, FRAGMENT_TAG)
                                .commitAllowingStateLoss();
                        fm.executePendingTransactions();
                    }
                    fragment.startPicker(token, isPhoto, mimeTypesJoined, allowMultiple);
                } catch (Throwable ignored) {
                    nativeOnUnavailable(token);
                }
            }
        });
    }

    private void startPicker(
            long token,
            boolean isPhoto,
            String mimeTypesJoined,
            boolean allowMultiple) {
        int requestCode = BASE_REQUEST_CODE + (nextRequestOffset & 0x0FFF);
        nextRequestOffset = (nextRequestOffset + 1) & 0x0FFF;
        if (nextRequestOffset == 0) {
            nextRequestOffset = 1;
        }
        pendingTokens.put(requestCode, token);

        if (isPhoto && Build.VERSION.SDK_INT >= 33) {
            Intent photoIntent = new Intent(ACTION_PICK_IMAGES);
            photoIntent.setType("image/*");
            try {
                startActivityForResult(photoIntent, requestCode);
                return;
            } catch (ActivityNotFoundException ignored) {
                // Fall back to ACTION_OPEN_DOCUMENT below on builds without Photo Picker.
            } catch (Throwable ignored) {
                pendingTokens.remove(requestCode);
                nativeOnUnavailable(token);
                return;
            }
        }

        Intent intent = buildIntent(isPhoto, mimeTypesJoined, allowMultiple);
        if (intent == null) {
            pendingTokens.remove(requestCode);
            nativeOnUnavailable(token);
            return;
        }
        try {
            startActivityForResult(intent, requestCode);
        } catch (Throwable ignored) {
            pendingTokens.remove(requestCode);
            nativeOnUnavailable(token);
        }
    }

    private static Intent buildIntent(
            boolean isPhoto,
            String mimeTypesJoined,
            boolean allowMultiple) {
        if (isPhoto) {
            Intent fallback = new Intent(Intent.ACTION_OPEN_DOCUMENT);
            fallback.addCategory(Intent.CATEGORY_OPENABLE);
            fallback.setType("image/*");
            return fallback;
        }

        String[] rawTypes = mimeTypesJoined == null ? new String[0] : mimeTypesJoined.split("\n");
        List<String> mimes = new ArrayList<>();
        for (String s : rawTypes) {
            String trimmed = s.trim();
            if (!trimmed.isEmpty()) {
                mimes.add(trimmed);
            }
        }
        Intent docIntent = new Intent(Intent.ACTION_OPEN_DOCUMENT);
        docIntent.addCategory(Intent.CATEGORY_OPENABLE);
        if (mimes.size() == 1) {
            docIntent.setType(mimes.get(0));
        } else {
            docIntent.setType("*/*");
            if (mimes.size() > 1) {
                docIntent.putExtra(
                        Intent.EXTRA_MIME_TYPES,
                        mimes.toArray(new String[0]));
            }
        }
        if (allowMultiple) {
            docIntent.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true);
        }
        return docIntent;
    }

    @Override
    public void onActivityResult(int requestCode, int resultCode, Intent data) {
        Long boxedToken = pendingTokens.get(requestCode);
        if (boxedToken == null) {
            super.onActivityResult(requestCode, resultCode, data);
            return;
        }
        pendingTokens.remove(requestCode);
        final long token = boxedToken;

        if (resultCode != Activity.RESULT_OK || data == null) {
            nativeOnCancelled(token);
            return;
        }

        final List<Uri> uris = new ArrayList<>();
        ClipData clip = data.getClipData();
        if (clip != null) {
            for (int i = 0; i < clip.getItemCount(); i++) {
                ClipData.Item item = clip.getItemAt(i);
                if (item != null && item.getUri() != null) {
                    uris.add(item.getUri());
                }
            }
        } else if (data.getData() != null) {
            uris.add(data.getData());
        }

        if (uris.isEmpty()) {
            nativeOnCancelled(token);
            return;
        }

        Activity activity = getActivity();
        if (activity == null) {
            nativeOnUnavailable(token);
            return;
        }
        final Context appContext = activity.getApplicationContext();

        // Copy content:// streams off the UI thread so large files never block frames.
        Thread worker = new Thread(new Runnable() {
            @Override
            public void run() {
                copyUrisAndDeliver(appContext, token, uris);
            }
        }, "lumina-android-picker-copy");
        worker.start();
    }

    private static void copyUrisAndDeliver(Context context, long token, List<Uri> uris) {
        File outDir = new File(context.getCacheDir(), "lumina_picker");
        if (!outDir.exists() && !outDir.mkdirs()) {
            nativeOnUnavailable(token);
            return;
        }
        ContentResolver resolver = context.getContentResolver();
        StringBuilder joined = new StringBuilder();
        int idx = 0;
        for (Uri uri : uris) {
            String displayName = sanitizeName(queryDisplayName(resolver, uri), idx);
            File target = new File(outDir, token + "_" + idx + "_" + displayName);
            if (copySingleUri(resolver, uri, target)) {
                if (joined.length() > 0) {
                    joined.append('\n');
                }
                joined.append(target.getAbsolutePath());
                idx++;
            }
        }
        if (joined.length() == 0) {
            nativeOnUnavailable(token);
        } else {
            nativeOnSelected(token, joined.toString());
        }
    }

    private static boolean copySingleUri(ContentResolver resolver, Uri uri, File target) {
        try (InputStream in = resolver.openInputStream(uri)) {
            if (in == null) {
                return false;
            }
            try (FileOutputStream out = new FileOutputStream(target)) {
                byte[] buf = new byte[16 * 1024];
                long total = 0;
                int n;
                while ((n = in.read(buf)) >= 0) {
                    total += n;
                    if (total > MAX_PICKER_FILE_BYTES) {
                        out.close();
                        //noinspection ResultOfMethodCallIgnored
                        target.delete();
                        return false;
                    }
                    out.write(buf, 0, n);
                }
                out.flush();
                return true;
            }
        } catch (Throwable ignored) {
            //noinspection ResultOfMethodCallIgnored
            target.delete();
            return false;
        }
    }

    private static String queryDisplayName(ContentResolver resolver, Uri uri) {
        Cursor cursor = null;
        try {
            cursor = resolver.query(
                    uri,
                    new String[]{OpenableColumns.DISPLAY_NAME},
                    null,
                    null,
                    null);
            if (cursor != null && cursor.moveToFirst()) {
                int col = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME);
                if (col >= 0) {
                    return cursor.getString(col);
                }
            }
        } catch (Throwable ignored) {
            // Fall through to default name.
        } finally {
            if (cursor != null) {
                cursor.close();
            }
        }
        return null;
    }

    private static String sanitizeName(String raw, int index) {
        if (raw == null || raw.trim().isEmpty()) {
            return "item_" + index;
        }
        StringBuilder sb = new StringBuilder(raw.length());
        for (int i = 0; i < raw.length() && sb.length() < 120; i++) {
            char c = raw.charAt(i);
            if (c == '/' || c == '\\' || c == '\0' || c == '\n' || c == '\r' || c < 0x20) {
                sb.append('_');
            } else {
                sb.append(c);
            }
        }
        String cleaned = sb.toString().trim();
        if (cleaned.isEmpty() || ".".equals(cleaned) || "..".equals(cleaned)) {
            return "item_" + index;
        }
        return cleaned;
    }
}
