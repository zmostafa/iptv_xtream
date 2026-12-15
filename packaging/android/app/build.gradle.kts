plugins {
    id("com.android.application")
}

// rustls-platform-verifier's Kotlin part must match the version of the Rust crate in Cargo.lock.
// The Rust side resolves it when the Android target is built (packaging/android/build-apk.sh).
val rustlsVerifierVersion: String = run {
    val lines = file("../../../Cargo.lock").readLines()
    val index = lines.indexOfFirst { it.trim() == "name = \"rustls-platform-verifier-android\"" }
    check(index >= 0) { "rustls-platform-verifier-android is missing from Cargo.lock: build the Rust library first" }
    lines.drop(index + 1).first { it.trimStart().startsWith("version = ") }.substringAfter('"').substringBefore('"')
}

android {
    namespace = "com.zyadmostafa.xtream"
    compileSdk = 35

    defaultConfig {
        applicationId = "com.zyadmostafa.xtream"
        minSdk = 26
        targetSdk = 35
        versionCode = 1
        versionName = "0.4.0"
        // The Shield (Tegra X1 and later) runs arm64.
        ndk {
            abiFilters += listOf("arm64-v8a")
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            // Sideloaded builds are signed with the debug key until a release key exists.
            signingConfig = signingConfigs.getByName("debug")
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

dependencies {
    implementation("org.rustls:rustls-platform-verifier:$rustlsVerifierVersion")
    // The verifier's Kotlin code needs the Kotlin stdlib, which its POM doesn't declare. Without it,
    // every HTTPS request fails (Android TLS trust). Same version as libmpv-android's POM.
    implementation("org.jetbrains.kotlin:kotlin-stdlib:2.2.10")
}
