package android.view;

public interface IRotationWatcher {
    void onRotationChanged(int to);

    abstract class Stub extends android.os.Binder implements IRotationWatcher {
    }
}
