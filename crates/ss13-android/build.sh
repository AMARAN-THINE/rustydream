#!/bin/bash
# build.sh [arm64-v8a|x86_64 ..]: makes rustydream.apk, signed with a key of your own (made if there is none). Needs Android's SDK
# (platform 34, build-tools 34.0.0) and NDK in ~/Android/Sdk, a JDK, and `rustup target add aarch64-linux-android`.
# FONTS=folder puts the game's own fonts in it (goonstation/interface/fonts); they are the game's, so only for yourself.
set -e
cd "$(dirname "$0")"; S=${ANDROID_HOME:-$HOME/Android/Sdk}; T=$S/build-tools/34.0.0; J=$S/platforms/android-34/android.jar
NDK=${ANDROID_NDK_HOME:-$(ls -d "$S"/ndk/* | sort -V | tail -1)}; B=$NDK/toolchains/llvm/prebuilt/linux-x86_64/bin; export ANDROID_NDK_HOME=$NDK
O=../../target/android; rm -rf $O/apk $O/classes $O/gen; mkdir -p $O/apk $O/classes $O/gen $O/assets/fonts
for abi in ${@:-arm64-v8a}; do
  case $abi in arm64-v8a) t=aarch64-linux-android;; x86_64) t=x86_64-linux-android;; *) echo "unknown: $abi"; exit 2;; esac
  u=${t//-/_}; export CARGO_TARGET_$(echo $u | tr a-z A-Z)_LINKER=$B/${t}30-clang CC_$u=$B/${t}30-clang AR_$u=$B/llvm-ar
  RUSTFLAGS="-C link-arg=-Wl,-z,max-page-size=16384" cargo build ${CARGO_FLAGS:---locked} --release --target $t -p ss13-android
  mkdir -p $O/apk/lib/$abi; $B/llvm-strip -o $O/apk/lib/$abi/libss13_android.so ../../target/$t/release/libss13_android.so
done
cp ../ss13-client/src/browser.js $O/assets/; [ -d "$FONTS" ] && cp "$FONTS"/*.{ttf,fon} $O/assets/fonts/ 2>/dev/null || true
$T/aapt2 compile --dir res -o $O/gen/res.zip
$T/aapt2 link -o $O/apk/base.apk -I $J --manifest AndroidManifest.xml -A $O/assets $O/gen/res.zip
# -parameters: without it Java 21 leaves names out that d8 of these build tools trips over.
javac -parameters -nowarn -Xlint:-options --release 11 -cp $J -d $O/classes $(find java -name '*.java')
$T/d8 --release --min-api 30 --lib $J --output $O/apk $(find $O/classes -name '*.class')
(cd $O/apk; zip -q0 base.apk classes.dex $(find lib -name '*.so'))
$T/zipalign -f -p 4 $O/apk/base.apk $O/apk/aligned.apk
K=${KEYSTORE:-$HOME/.android/rustydream.keystore}; [ -e "$K" ] || { mkdir -p "$(dirname "$K")"; keytool -genkeypair -keystore "$K" -storepass android -keypass android -alias me -keyalg RSA -keysize 2048 -validity 10000 -dname CN=RustyDream 2>/dev/null; }
$T/apksigner sign --ks "$K" --ks-pass pass:android --out $O/rustydream.apk $O/apk/aligned.apk
ls -la $O/rustydream.apk
