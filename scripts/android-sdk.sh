#!/usr/bin/env bash
# Prints the Android SDK to build with: ANDROID_HOME when it names one, else
# where Android Studio or Homebrew's android-commandlinetools put it, else
# nothing. A shell can export an ANDROID_HOME left over from an SDK since
# removed, which Gradle would take at its word. apps/android/local.properties
# still wins over all of these.
for d in "${ANDROID_HOME:-}" "$HOME/Library/Android/sdk" "$HOME/Android/Sdk" \
    /opt/homebrew/share/android-commandlinetools /usr/local/share/android-commandlinetools; do
    if [ -n "$d" ] && [ -d "$d/platforms" ]; then
        echo "$d"
        exit
    fi
done
