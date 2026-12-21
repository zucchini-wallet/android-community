import java.security.MessageDigest

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.plugin.compose")
}

abstract class BuildWalletEngine : Exec() {
    @get:OutputDirectory
    abstract val jniLibs: DirectoryProperty
}

// The client must agree with the gateway on chain, token, contract and precision.
// Reject unreviewed replacements, including metadata fetched during a build.
val catalogFile = layout.projectDirectory.file("src/main/res/raw/intents_assets_v1.json")
val verifyAssetCatalog = tasks.register("verifyAssetCatalog") {
    inputs.file(catalogFile)
    doLast {
        val digest = MessageDigest.getInstance("SHA-256").digest(catalogFile.asFile.readBytes())
            .joinToString("") { "%02x".format(it) }
        check(digest == "d5e3f2bc0185cf6d6ea9c7624e143354f3502860c7393f9fb72e12030594c4fa") {
            "The bundled asset catalog must match the reviewed client and gateway policy."
        }
    }
}
tasks.named("preBuild") { dependsOn(verifyAssetCatalog) }

android {
    namespace = "xyz.zucchinifi.wallet"
    compileSdk = 37
    ndkVersion = "30.0.16248370"

    defaultConfig {
        applicationId = "xyz.zucchinifi.wallet"
        manifestPlaceholders["oauthScheme"] = "zucchini"
        minSdk = 28
        targetSdk = 37
        versionCode = 8
        versionName = "0.2.2"
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
        ndk {
            abiFilters += setOf("arm64-v8a", "x86_64")
        }
    }

    // Keep debug wallets and callbacks separate from the store release.
    // The in-app picker can select a language different from the device language.
    bundle.language.enableSplit = false

    buildFeatures {
        compose = true
    }

    buildTypes.named("debug") {
        applicationIdSuffix = ".community.debug"
        manifestPlaceholders["oauthScheme"] = "zucchini.community.testing"
    }
}

val ndkDirectory = androidComponents.sdkComponents.ndkDirectory
androidComponents.onVariants { variant ->
    val engine = rootProject.layout.projectDirectory.dir("native")
    val script = rootProject.layout.projectDirectory.file("scripts/build-wallet-engine.sh")
    val walletEnvironment = if (variant.buildType == "debug") "staging" else "production"
    val job = tasks.register<BuildWalletEngine>("build${variant.name.replaceFirstChar(Char::uppercase)}WalletEngine") {
        inputs.files(
            script, rootProject.layout.projectDirectory.file("scripts/android-build-paths.py"),
            engine.file("Cargo.toml"), engine.file("Cargo.lock"),
            engine.file(".cargo/config.toml"), engine.file("rust-toolchain.toml")
        )
        inputs.dir(engine.dir("src"))
        inputs.dir(engine.dir("shared"))
        inputs.property("walletEnvironment", walletEnvironment)
        inputs.property("ndkVersion", android.ndkVersion)
        doFirst {
            environment("ANDROID_NDK_HOME", ndkDirectory.get().asFile.absolutePath)
            commandLine("bash", script.asFile.absolutePath, jniLibs.get().asFile.absolutePath, walletEnvironment)
        }
    }
    variant.sources.jniLibs?.addGeneratedSourceDirectory(job, BuildWalletEngine::jniLibs)
}

dependencies {
    val composeBom = platform("androidx.compose:compose-bom:2026.08.00")

    implementation(composeBom)
    implementation("androidx.activity:activity-compose:1.13.0")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.ui:ui")
    implementation("com.google.zxing:core:3.5.4")
    implementation("com.journeyapps:zxing-android-embedded:4.3.0")
    testImplementation("junit:junit:4.13.2")
    androidTestImplementation("androidx.test.ext:junit:1.3.0")
    androidTestImplementation("androidx.test:runner:1.7.0")
}

