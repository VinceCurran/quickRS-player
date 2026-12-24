#!/usr/bin/env bash
# Makes inbox.dex from Inbox.java. Run it after changing Inbox.java, and commit both.
# Needs a JDK and the Android SDK (ANDROID_HOME) with platform 35 and some build-tools.
set -euo pipefail
cd "$(dirname "$0")"
sdk="${ANDROID_HOME:?set ANDROID_HOME to the Android SDK}"
jar="$sdk/platforms/android-35/android.jar"
d8=$(ls "$sdk"/build-tools/*/d8 | sort -V | tail -1)
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
# (the compiler by its class: some JDK packages leave the javac command out)
java -m jdk.compiler/com.sun.tools.javac.Main -source 8 -target 8 -nowarn -Xlint:-options -bootclasspath "$jar" -d "$out" Inbox.java
"$d8" --release --min-api 26 --lib "$jar" --output "$out" "$out"/io/github/quickrs/*.class
mv "$out/classes.dex" inbox.dex
ls -l inbox.dex
