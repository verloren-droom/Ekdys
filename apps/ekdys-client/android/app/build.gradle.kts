plugins {
    id("com.android.application")
    // The Flutter Gradle Plugin must be applied after the Android and Kotlin Gradle plugins.
    id("dev.flutter.flutter-gradle-plugin")
}

val cliRuntime = layout.projectDirectory.dir("ekdys-runtime")
val unsignedRelease = providers.gradleProperty("ekdysUnsignedRelease").map { it.toBoolean() }.orElse(false)

android {
    namespace = "com.benfach.ekdys.client"
    compileSdk = flutter.compileSdkVersion
    ndkVersion = flutter.ndkVersion
    sourceSets.getByName("main").java.srcDir("../../../ekdys-cli/platform/android")
    sourceSets.getByName("main").jniLibs.srcDir(cliRuntime)

    packaging.jniLibs {
        useLegacyPackaging = true
        keepDebugSymbols += setOf("**/libekdys_cli.so", "**/libekdys_worker.so", "**/libekdys_account.so")
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    defaultConfig {
        applicationId = "com.benfach.ekdys.client"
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
        if (unsignedRelease.get()) {
            ndk.abiFilters.add("arm64-v8a")
        }
    }

    buildTypes {
        release {
            // The distribution script signs the aligned candidate outside Gradle.
            signingConfig = if (unsignedRelease.get()) null else signingConfigs.getByName("debug")
        }
    }
}

tasks.named("preBuild") {
    doFirst {
        for (name in listOf("libekdys_cli.so", "libekdys_worker.so", "libekdys_account.so")) {
            check(cliRuntime.file("arm64-v8a/$name").asFile.isFile) {
                "Build the Android runtime through python3 -m scripts.checks.client android."
            }
        }
    }
}

kotlin {
    compilerOptions {
        jvmTarget = org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17
    }
}

dependencies {
    testImplementation("junit:junit:4.13.2")
}

flutter {
    source = "../.."
}
