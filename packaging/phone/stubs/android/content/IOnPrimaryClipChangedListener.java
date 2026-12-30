package android.content;

public interface IOnPrimaryClipChangedListener {
    void dispatchPrimaryClipChanged();

    abstract class Stub extends android.os.Binder implements IOnPrimaryClipChangedListener {
    }
}
