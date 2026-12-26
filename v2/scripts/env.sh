# Source this before building: finds the JDK and Android SDK used by this project.
: "${JAVA_HOME:=$HOME/.cache/linkable-build/jdk}"
: "${ANDROID_SDK_ROOT:=$HOME/.cache/linkable-build/sdk}"
export JAVA_HOME ANDROID_SDK_ROOT ANDROID_HOME="$ANDROID_SDK_ROOT"
export GRADLE_USER_HOME="${GRADLE_USER_HOME:-$HOME/.cache/linkable-build/gradle-home}"
export PATH="$JAVA_HOME/bin:$ANDROID_SDK_ROOT/platform-tools:$PATH"
