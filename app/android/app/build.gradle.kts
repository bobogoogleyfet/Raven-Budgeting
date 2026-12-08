import java.util.Base64
import java.util.Properties

plugins {
    id("com.android.application")
    // The Flutter Gradle Plugin must be applied after the Android and Kotlin Gradle plugins.
    id("dev.flutter.flutter-gradle-plugin")
}

// The demo is a separate app, not a mode of this one. Same package means the
// demo installs over the real app and lands in its private directory, which is
// where the real database lives — so it takes a package of its own and sits
// beside the real app instead of replacing it.
//
// Keyed on the same RAVEN_DEMO flag the Dart side reads, so no build can be a
// demo to Dart and the real app to Android. Flutter hands its --dart-define
// values to Gradle as one comma-separated list of base64 "KEY=VALUE" strings.
val isDemo: Boolean = project.findProperty("dart-defines")
    ?.toString()
    ?.split(",")
    ?.filter { it.isNotEmpty() }
    ?.any { String(Base64.getDecoder().decode(it)) == "RAVEN_DEMO=true" }
    ?: false

// Android only lets an app update over a copy signed with the same key, and
// the debug key is whatever this machine happened to generate: once it is
// regenerated, the installed app can only be replaced by uninstalling it,
// books and all. So a release is signed with a key kept on purpose, outside
// the repo where neither `git clean` nor a fresh worktree can lose it.
//
// Read lazily, when a release is actually being signed, so a debug build — the
// demo, `flutter run` — needs no key at all. A release without one fails
// rather than falling back to the debug key, which would only move the
// uninstall to the next update.
val releaseKeyProperties: File = System.getenv("RAVEN_KEY_PROPERTIES")
    ?.let { File(it) }
    ?: File(System.getProperty("user.home"), ".config/raven-budgeting/android/key.properties")

android {
    namespace = "com.tannerhathaway.app"
    compileSdk = flutter.compileSdkVersion
    ndkVersion = flutter.ndkVersion

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    defaultConfig {
        // TODO: Specify your own unique Application ID (https://developer.android.com/studio/build/application-id.html).
        applicationId = "com.tannerhathaway.app"
        // You can update the following values to match your application needs.
        // For more information, see: https://flutter.dev/to/review-gradle-config.
        minSdk = flutter.minSdkVersion
        targetSdk = flutter.targetSdkVersion
        // Uses the version code from pubspec.yaml. When using split APKs, 1000 * ABI_VERSION
        // is added automatically by Flutter. (https://developer.android.com/studio/build/configure-apk-splits#configure-APK-versions)
        // You can force using the value of versionCode by specifying the `-P force-version-code-ignoring-abi=true`
        // flag during build.
        versionCode = flutter.versionCode
        versionName = flutter.versionName

        if (isDemo) applicationIdSuffix = ".demo"
        manifestPlaceholders["appLabel"] = if (isDemo) "Raven Demo" else "Raven Budgeting"
    }

    signingConfigs {
        create("release") {
            if (releaseKeyProperties.isFile) {
                val props = Properties()
                releaseKeyProperties.inputStream().use { props.load(it) }
                storeFile = File(props.getProperty("storeFile"))
                storePassword = props.getProperty("storePassword")
                keyAlias = props.getProperty("keyAlias")
                keyPassword = props.getProperty("keyPassword")
            }
        }
    }

    buildTypes {
        // A debug build is always the demo, which is what `flutter run` makes.
        // Under the real package it would be signed with the debug key, which
        // the installed release does not match — and the flutter tool answers
        // that by uninstalling the release, books and all. lib/main.dart makes
        // the same call (`isDemo`), so Dart and Android cannot disagree.
        debug {
            if (!isDemo) applicationIdSuffix = ".demo"
            manifestPlaceholders["appLabel"] = "Raven Demo"
        }
        release {
            signingConfig = signingConfigs.getByName("release")
        }
    }
}

kotlin {
    compilerOptions {
        jvmTarget = org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17
    }
}

flutter {
    source = "../.."
}

tasks.matching { it.name == "preReleaseBuild" }
    .configureEach {
        doFirst {
            if (!releaseKeyProperties.isFile) {
                throw GradleException(
                    "no release signing key at $releaseKeyProperties; see docs/android-signing.md. " +
                        "Signing with the debug key instead would make the next update need an uninstall.",
                )
            }
        }
    }
