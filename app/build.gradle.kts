import java.security.MessageDigest

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.plugin.compose")
}

abstract class BuildWalletEngine : Exec() {
    @get:OutputDirectory
    abstract val jniLibs: DirectoryProperty
}

// Only a release built with the separately reviewed catalog can use the official
// identifier. Neither the catalog nor any signing configuration belongs in Git.
abstract class SupplyCatalog : DefaultTask() {
    @get:InputFile @get:PathSensitive(PathSensitivity.NONE)
    abstract val inventory: RegularFileProperty
    @get:OutputDirectory abstract val resources: DirectoryProperty
    @TaskAction fun writeCatalog() {
        val bytes = inventory.get().asFile.readBytes()
        val digest = MessageDigest.getInstance("SHA-256")
            .digest(bytes).joinToString("") { "%02x".format(it) }
        check(digest == "d5e3f2bc0185cf6d6ea9c7624e143354f3502860c7393f9fb72e12030594c4fa") {
            "Use the reviewed Android catalog. Live or modified token lists are not accepted."
        }
        val output = resources.file("raw/intents_assets_v1.json").get().asFile
        output.parentFile.mkdirs()
        output.writeBytes(bytes)
    }
}

val productionCatalog = providers.gradleProperty("walletProductionCatalog")

android {
    namespace = "xyz.zucchinifi.wallet"
    compileSdk = 37
    ndkVersion = "30.0.16248370"

    defaultConfig {
        applicationId = "xyz.zucchinifi.wallet.community"
        manifestPlaceholders["oauthScheme"] = "zucchini.community"
        minSdk = 28
        targetSdk = 37
        versionCode = 7
        versionName = "0.2.1"
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
        ndk {
            abiFilters += setOf("arm64-v8a", "x86_64")
        }
    }

    // Debug always has an isolated application ID, even with the release property.
    // The in-app picker can select a language different from the device language.
    bundle.language.enableSplit = false

    buildFeatures {
        compose = true
    }

    buildTypes.named("debug") {
        applicationIdSuffix = ".debug"
        manifestPlaceholders["oauthScheme"] = "zucchini.community.testing"
    }
}

val ndkDirectory = androidComponents.sdkComponents.ndkDirectory
androidComponents.onVariants { variant ->
    if (variant.buildType == "release" && productionCatalog.isPresent) {
        variant.applicationId.set("xyz.zucchinifi.wallet")
        variant.manifestPlaceholders.put("oauthScheme", "zucchini")
        val file = rootProject.file(productionCatalog.get())
        require(file.canonicalFile.toPath().let { !it.startsWith(rootProject.projectDir.canonicalFile.toPath()) }) {
            "Keep the production catalog outside the source tree."
        }
        val supply = tasks.register<SupplyCatalog>("supplyReleaseCatalog") {
            inventory.set(file)
        }
        variant.sources.res?.addGeneratedSourceDirectory(supply, SupplyCatalog::resources)
    }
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

