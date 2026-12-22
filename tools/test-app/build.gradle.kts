// An app that does nothing but buy: the purchases it makes are what
// tools/live-check checks the crate against.
//
// Google Play ties purchases to the application ID, so each developer builds
// the app with an ID of their own:
//
//     gradle assembleDebug -PapplicationId=com.yourname.billingtest

plugins {
    id("com.android.application") version "9.5.3"
}

// A property that is set to nothing counts as not set.
fun setting(name: String): String? = providers.gradleProperty(name).orNull?.takeIf { it.isNotBlank() }

android {
    namespace = "gpb.testapp"
    compileSdk = 36

    defaultConfig {
        applicationId = setting("applicationId") ?: "com.example.billingtest"
        // The automatic protection Google Play turns on for a new app asks for
        // 24 or later.
        minSdk = 24
        targetSdk = 36
        versionCode = setting("versionCode")?.toInt() ?: 1
        versionName = "1.0"
    }

    // Google Play wants every bundle signed with the same key. When that key
    // is given the debug build is signed with it too, so that a build from
    // one machine installs over a build from another.
    val keystore = setting("keystoreFile")
    if (keystore != null) {
        signingConfigs {
            create("upload") {
                storeFile = file(keystore)
                storePassword = setting("keystorePassword")
                keyAlias = setting("keyAlias")
                keyPassword = setting("keyPassword")
            }
        }
        buildTypes {
            debug { signingConfig = signingConfigs["upload"] }
            release { signingConfig = signingConfigs["upload"] }
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    lint {
        checkReleaseBuilds = false
    }
}

dependencies {
    implementation("com.android.billingclient:billing:9.2.1")
}
