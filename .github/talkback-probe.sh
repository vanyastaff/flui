#!/usr/bin/env bash
# What TalkBack on this image answers to: a temporary look, taken back before the merge.
set -uo pipefail
P=com.google.android.marvin.talkback
S=$P/$P.TalkBackService
D=/data/user_de/0/$P
say() { printf '\n=== %s\n' "$*"; }
sh_() { timeout 60 adb shell "$@" 2>&1; }
shot() {
  timeout 30 adb exec-out screencap -p > "$1.png"
  echo "shot $1.png $(base64 -w0 "$1.png")"
}
heard() {
  say "log after $1"
  timeout 30 adb logcat -d -v tag | grep -iE "speak|speech|talkback:|Utterance|KeyCombo|keymap" | cut -c1-300 | tail -n "${2:-40}"
  adb logcat -c
}

say root; adb root; sleep 3; adb wait-for-device
sh_ getprop ro.build.fingerprint
adb logcat -G 16M
say package
sh_ dumpsys package $P | grep -E 'versionName|versionCode|dataDir|granted=' | head -40
sh_ "pm list packages | grep -iE 'tts|talkback'"
APK=$(sh_ pm path $P | head -1 | sed 's/package://' | tr -d '\r')
timeout 120 adb pull "$APK" talkback.apk
AAPT=$(ls -d "$ANDROID_HOME"/build-tools/*/aapt2 | tail -1)
say "preference names"
"$AAPT" dump resources talkback.apk | grep -A2 -iE 'string/pref_.*(log|first|speech_output|keymap|modifier|tts_overlay|onboard|update_welcome)' | head -90
for p in POST_NOTIFICATIONS READ_PHONE_STATE BLUETOOTH_CONNECT RECORD_AUDIO; do
  sh_ pm grant $P android.permission.$p
done

say "first start"
adb logcat -c
sh_ settings put secure enabled_accessibility_services $S
sh_ settings put secure accessibility_enabled 1
sleep 25
sh_ dumpsys accessibility | head -60 | cut -c1-400
sh_ dumpsys window | grep -E 'mCurrentFocus|mFocusedApp'
sh_ "ls -la $D/shared_prefs; cat $D/shared_prefs/*.xml" | head -80
shot first
heard "first start" 60

say "log level verbose, tutorial passed"
sh_ settings delete secure enabled_accessibility_services
sh_ settings put secure accessibility_enabled 0
sleep 3
sh_ am force-stop $P
F=$D/shared_prefs/${P}_preferences.xml
OWNER=$(sh_ stat -c %u:%g $D | tr -d '\r')
timeout 30 adb pull "$F" prefs.xml || printf "<?xml version='1.0' encoding='utf-8' standalone='yes' ?>\n<map>\n</map>\n" > prefs.xml
sed -i -E '/"pref_log_level"|"first_time_user"/d; s#<map */>#<map>\n</map>#; s#</map>#    <string name="pref_log_level">2</string>\n    <boolean name="first_time_user" value="false" />\n</map>#' prefs.xml
cat prefs.xml
timeout 30 adb push prefs.xml "$F"
sh_ "chown $OWNER $F; chmod 660 $F; restorecon $F"
sh_ am start -W -a android.settings.SETTINGS
adb logcat -c
sh_ settings put secure enabled_accessibility_services $S
sh_ settings put secure accessibility_enabled 1
sleep 15
sh_ dumpsys window | grep -E 'mCurrentFocus|mFocusedApp'
sh_ cat "$F" | head -40
shot second
heard "second start" 80

say "Alt+Right from input"
sh_ input keycombination KEYCODE_ALT_LEFT KEYCODE_DPAD_RIGHT
sleep 4; heard "input keycombination"

say "Alt+Right from the emulator's console"
timeout 20 adb emu event send EV_KEY:KEY_LEFTALT:1 EV_KEY:KEY_RIGHT:1
timeout 20 adb emu event send EV_KEY:KEY_RIGHT:0 EV_KEY:KEY_LEFTALT:0
sleep 4; heard "console"

say "uinput, numbers"
sh_ "ls -la /dev/uinput; which uinput; id"
KEYS=$(seq -s, 1 120)
{
  printf '{"id":1,"command":"register","name":"FLUI Driver Keyboard","vid":6353,"pid":43982,"bus":"usb","configuration":[{"type":100,"data":[1]},{"type":101,"data":[%s]}]}\n' "$KEYS"
  sleep 5
  printf '{"id":1,"command":"inject","events":[1,56,1,0,0,0]}\n{"id":1,"command":"inject","events":[1,106,1,0,0,0]}\n'
  sleep 0.2
  printf '{"id":1,"command":"inject","events":[1,106,0,0,0,0]}\n{"id":1,"command":"inject","events":[1,56,0,0,0,0]}\n'
  sleep 4
  adb shell cat /proc/bus/input/devices < /dev/null | grep -A8 -i flui >&2
  adb shell dumpsys input < /dev/null | grep -A12 'FLUI Driver Keyboard' | head -40 >&2
} | timeout 60 adb shell uinput - 2>&1
heard "uinput numbers"

say "uinput, names, three chords"
{
  NAMES=$(for k in LEFTALT RIGHT LEFT ENTER LEFTCTRL A Q W E R T Y SPACE TAB; do printf '"KEY_%s",' $k; done)
  printf '{"id":1,"command":"register","name":"FLUI Driver Keyboard","vid":6353,"pid":43982,"bus":"usb","configuration":[{"type":"UI_SET_EVBIT","data":["EV_KEY"]},{"type":"UI_SET_KEYBIT","data":[%s]}]}\n' "${NAMES%,}"
  sleep 5
  for key in KEY_RIGHT KEY_RIGHT KEY_LEFT; do
    printf '{"id":1,"command":"inject","events":["EV_KEY","KEY_LEFTALT",1,"EV_SYN","SYN_REPORT",0]}\n{"id":1,"command":"inject","events":["EV_KEY","%s",1,"EV_SYN","SYN_REPORT",0]}\n' $key
    sleep 0.2
    printf '{"id":1,"command":"inject","events":["EV_KEY","%s",0,"EV_SYN","SYN_REPORT",0]}\n{"id":1,"command":"inject","events":["EV_KEY","KEY_LEFTALT",0,"EV_SYN","SYN_REPORT",0]}\n' $key
    sleep 3
  done
} | timeout 60 adb shell uinput - 2>&1
heard "uinput names" 80
shot third
say "all tags of TalkBack's process"
PID=$(sh_ pidof $P | tr -d '\r')
sh_ input keycombination KEYCODE_ALT_LEFT KEYCODE_DPAD_RIGHT
sleep 3
timeout 30 adb logcat -d -v tag --pid="$PID" | cut -c1-260 | tail -n 60
exit 0
