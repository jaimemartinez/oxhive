package android.view;

public final class MotionEvent extends InputEvent {
    public static final class PointerProperties { public int id, toolType; }
    public static final class PointerCoords { public float x, y, pressure, size; public void setAxisValue(int axis, float value) { } }
    public static MotionEvent obtain(long downTime, long eventTime, int action, int count, PointerProperties[] who, PointerCoords[] where, int meta, int buttons, float xPrecision, float yPrecision, int device, int edges, int source, int flags) { return null; }
    public void recycle() { }
}
