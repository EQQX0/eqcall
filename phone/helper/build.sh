#!/bin/sh
# Builds the helper jar the PC app carries. ANDROID_TOOLS holds build-tools and
# platform (see README).
set -e
cd "$(dirname "$0")"
rm -rf out && mkdir -p out/classes
javac -source 17 -target 17 -nowarn -cp "$ANDROID_TOOLS/platform/android-36/android.jar" -d out/classes Helper.java
java -cp "$ANDROID_TOOLS/bt/android-16/lib/d8.jar" com.android.tools.r8.D8 --min-api 33 \
    --lib "$ANDROID_TOOLS/platform/android-36/android.jar" --output ../../pc/helper.jar out/classes/*.class
rm -rf out
