#!/bin/sh
# Builds the phone app, EQcall.apk, signed with this machine's Android debug key.
# ANDROID_TOOLS holds build-tools and platform (see README). Needs a JDK and Python.
set -e
cd "$(dirname "$0")"
BT="$ANDROID_TOOLS/bt/android-16"
JAR="$ANDROID_TOOLS/platform/android-36/android.jar"
rm -rf out && mkdir -p out/classes out/gen out/dex
"$BT/aapt2" compile --dir res -o out/res.zip
"$BT/aapt2" link -o out/unaligned.apk -I "$JAR" --manifest AndroidManifest.xml --java out/gen out/res.zip
javac -source 17 -target 17 -nowarn -cp "$JAR" -d out/classes src/com/eqq/eqcall/*.java out/gen/com/eqq/eqcall/R.java
java -cp "$BT/lib/d8.jar" com.android.tools.r8.D8 --min-api 31 --lib "$JAR" --output out/dex \
    $(find out/classes -name '*.class')
python -c "import zipfile; zipfile.ZipFile('out/unaligned.apk','a').write('out/dex/classes.dex','classes.dex')"
"$BT/zipalign" -f -p 4 out/unaligned.apk EQcall.apk
java -jar "$BT/lib/apksigner.jar" sign --ks "$HOME/.android/debug.keystore" --ks-pass pass:android EQcall.apk
rm -rf out EQcall.apk.idsig
