if [ "$(getprop sys.boot_completed)" = 1 ] && [ "$(settings get global oxhive_ready)" != 2 ]; then
settings put global device_provisioned 1
settings put secure user_setup_complete 1
pm disable-user --user 0 org.lineageos.setupwizard
locksettings set-disabled true
settings put system screen_off_timeout 2147483647
settings put global stay_on_while_plugged_in 7
settings put system show_touches 0
settings put global disable_window_blurs 1
settings put global window_animation_scale 0.5
settings put global transition_animation_scale 0.5
settings put global animator_duration_scale 0.5
cmd overlay enable-exclusive --user 0 --category com.android.internal.systemui.navbar.threebutton
settings put global device_name Oxhive
settings put global adb_enabled 0
settings put global oxhive_ready 2
input keyevent HOME
fi >/dev/null 2>&1
(cmd network_time_update_service force_refresh </dev/null >/dev/null 2>&1 &)
