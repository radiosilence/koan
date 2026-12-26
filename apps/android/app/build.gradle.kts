import javax.inject.Inject

plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.compose)
    alias(libs.plugins.kotlin.serialization)
}

/** The commit built, short; "unknown" outside a checkout. */
val commit = providers.exec {
    commandLine("git", "rev-parse", "--short=8", "HEAD")
    isIgnoreExitValue = true
}.standardOutput.asText.map { it.trim().ifEmpty { "unknown" } }

/**
 * The Kotlin half of rustls-platform-verifier must be the version of the
 * `rustls-platform-verifier-android` crate the core is built with, so it is
 * read from Cargo.lock rather than pinned twice.
 */
val rustlsPlatformVerifier = providers.fileContents(rootProject.layout.projectDirectory.file("../../Cargo.lock"))
    .asText.map { lock ->
        val lines = lock.lines()
        val at = lines.indexOfFirst { it.trim() == "name = \"rustls-platform-verifier-android\"" }
        check(at >= 0) { "rustls-platform-verifier-android is not in Cargo.lock" }
        lines[at + 1].substringAfter('"').substringBefore('"')
    }.get()

/** The ABIs the core is built for. `-Pabis=arm64-v8a` builds one, for a device or an emulator on Apple silicon. */
val koanAbis = providers.gradleProperty("abis").orElse("arm64-v8a,x86_64").map { it.split(",") }

android {
    namespace = "cc.blit.koan"
    compileSdk = 37
    ndkVersion = "30.0.16248370"

    defaultConfig {
        applicationId = "cc.blit.koan"
        minSdk = 29
        targetSdk = 37
        // CI passes the time, since Google Play takes each version code once.
        versionCode = providers.gradleProperty("versionCode").orNull?.toInt() ?: 1
        versionName = "0.88.0"
        // Which build a tester's log came from.
        buildConfigField("String", "COMMIT", "\"${commit.get()}\"")
        // Only what the core is built for: a device would otherwise pick a
        // 32-bit ABI that JNA ships and koan does not, and fail to load.
        ndk { abiFilters += koanAbis.get() }
        // The walk (`mise run android:walk`): pages driven and screenshotted on a device.
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
    }

    // The release key when the build is given it, as CI is: every APK it
    // builds is then an update to the last. Without it, this machine's debug
    // key, so a local build still sideloads. The key and its password live in
    // 1Password and in the repository's secrets, never here.
    val releaseKeystore = providers.environmentVariable("KOAN_ANDROID_KEYSTORE").orNull
    signingConfigs {
        if (releaseKeystore != null) {
            create("release") {
                storeFile = file(releaseKeystore)
                storeType = "pkcs12"
                storePassword = providers.environmentVariable("KOAN_ANDROID_KEYSTORE_PASSWORD").get()
                keyAlias = "koan"
                keyPassword = storePassword
            }
        }
    }

    buildTypes {
        release {
            signingConfig = signingConfigs.findByName("release") ?: signingConfigs.getByName("debug")
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
        }
    }

    buildFeatures {
        compose = true
        buildConfig = true
    }

    // Lint cannot read the ABIs through the `abis` property, so it reports
    // x86_64 missing even in the default build, which carries it.
    lint {
        disable += "ChromeOsAbiSupport"
    }

    // Robolectric renders composables in unit tests, which needs the app's resources.
    testOptions {
        unitTests.isIncludeAndroidResources = true
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_21
        targetCompatibility = JavaVersion.VERSION_21
    }
}

kotlin {
    jvmToolchain(21)
}

/**
 * koan-core, built with cargo-ndk for each ABI into `jniLibs`, and the Kotlin
 * bindings uniffi generates from the built library.
 *
 * Always a release build of the core: a debug one decodes too slowly to keep
 * the audio fed.
 */
abstract class KoanFfi @Inject constructor(private val exec: ExecOperations) : DefaultTask() {
    @get:Input
    abstract val abis: ListProperty<String>

    @get:Input
    abstract val minSdk: Property<Int>

    @get:Internal
    abstract val workspace: DirectoryProperty

    @get:Internal
    abstract val ndk: DirectoryProperty

    @get:OutputDirectory
    abstract val jniLibs: DirectoryProperty

    @get:OutputDirectory
    abstract val kotlin: DirectoryProperty

    private val triples = mapOf(
        "arm64-v8a" to "aarch64-linux-android",
        "armeabi-v7a" to "armv7-linux-androideabi",
        "x86" to "i686-linux-android",
        "x86_64" to "x86_64-linux-android",
    )

    @TaskAction
    fun build() {
        val root = workspace.get().asFile
        exec.exec {
            workingDir = root
            environment("ANDROID_NDK_HOME", ndk.get().asFile.path)
            commandLine(
                listOf("cargo", "ndk", "--platform", minSdk.get().toString()) +
                    abis.get().flatMap { listOf("-t", it) } +
                    listOf("rustc", "--release", "-p", "koan-ffi", "--crate-type", "cdylib"),
            )
        }
        // Not cargo-ndk's `-o`, which copies every dependency's cdylib too, the
        // build machine's own among them, and fails where one is not a `.so`.
        val target = System.getenv("CARGO_TARGET_DIR")?.let(root::resolve) ?: root.resolve("target")
        val libs = jniLibs.get().asFile
        libs.deleteRecursively()
        for (abi in abis.get()) {
            target.resolve("${triples.getValue(abi)}/release/libkoan_ffi.so").copyTo(libs.resolve("$abi/libkoan_ffi.so"))
        }
        val lib = libs.resolve("${abis.get().first()}/libkoan_ffi.so")
        kotlin.get().asFile.deleteRecursively()
        exec.exec {
            workingDir = root
            commandLine(
                "cargo", "run", "-q", "-p", "uniffi-bindgen", "--",
                "generate", "--library", lib.path, "--language", "kotlin", "--no-format",
                "--out-dir", kotlin.get().asFile.path,
            )
        }
    }
}

val koanFfi = tasks.register<KoanFfi>("koanFfi") {
    abis.set(koanAbis)
    minSdk.set(android.defaultConfig.minSdk!!)
    workspace.set(rootProject.layout.projectDirectory.dir("../.."))
    ndk.set(androidComponents.sdkComponents.ndkDirectory)
    jniLibs.set(layout.buildDirectory.dir("koan-ffi/jniLibs"))
    kotlin.set(layout.buildDirectory.dir("koan-ffi/kotlin"))
    // cargo knows what changed; Gradle cannot see the Rust sources.
    outputs.upToDateWhen { false }
}

/**
 * The Android framework jars Robolectric runs the tests on, resolved by
 * Gradle rather than fetched by Robolectric at test time, so they come from
 * Gradle's cache and repositories like any dependency. Every level is the
 * same module at another version, so each has a configuration of its own:
 * one configuration would resolve them to the newest alone.
 */
val robolectricSdks = mapOf(
    33 to libs.robolectric.sdk33,
    34 to libs.robolectric.sdk34,
    35 to libs.robolectric.sdk35,
).map { (level, jar) ->
    configurations.create("robolectricSdk$level") {
        isCanBeConsumed = false
        isTransitive = false
        dependencies.addLater(jar)
    }
}

/** Robolectric's offline dependency directory: each jar named `<artifact>-<version>.jar`, as Gradle names them. */
val robolectricJars = tasks.register<Sync>("robolectricJars") {
    from(robolectricSdks)
    into(layout.buildDirectory.dir("robolectric"))
}

/**
 * Runs Robolectric offline against [jars]. A level the tests ask for with no
 * jar there fails the test instead of downloading one.
 */
abstract class RobolectricOffline : CommandLineArgumentProvider {
    @get:InputFiles
    @get:PathSensitive(PathSensitivity.NAME_ONLY)
    abstract val jars: DirectoryProperty

    override fun asArguments() = listOf(
        "-Drobolectric.offline=true",
        "-Drobolectric.dependency.dir=${jars.get().asFile.path}",
    )
}

tasks.withType<Test>().configureEach {
    jvmArgumentProviders.add(
        objects.newInstance<RobolectricOffline>().apply {
            jars.fileProvider(robolectricJars.map { it.destinationDir })
        },
    )
}

androidComponents {
    onVariants { variant ->
        variant.sources.jniLibs?.addGeneratedSourceDirectory(koanFfi, KoanFfi::jniLibs)
        variant.sources.kotlin?.addGeneratedSourceDirectory(koanFfi, KoanFfi::kotlin)
    }
}

dependencies {
    implementation(libs.androidx.core.ktx)
    implementation(libs.androidx.activity.compose)
    implementation(libs.androidx.lifecycle.runtime.compose)
    implementation(libs.androidx.lifecycle.viewmodel.compose)
    implementation(libs.kotlinx.coroutines.android)
    implementation(libs.media3.session)
    implementation(libs.androidx.navigation3.runtime)
    implementation(libs.androidx.navigation3.ui)
    implementation(libs.androidx.lifecycle.viewmodel.navigation3)
    implementation(libs.kotlinx.serialization.core)
    implementation(libs.coil.compose)
    implementation(libs.jna) { artifact { type = "aar" } }
    implementation("org.rustls:rustls-platform-verifier:$rustlsPlatformVerifier")
    implementation(platform(libs.compose.bom))
    implementation(libs.compose.ui)
    implementation(libs.compose.ui.tooling.preview)
    implementation(libs.compose.material3)
    implementation(libs.reorderable)
    debugImplementation(libs.compose.ui.tooling)
    debugImplementation(libs.compose.ui.test.manifest)
    testImplementation(libs.junit)
    testImplementation(libs.kotlinx.coroutines.test)
    testImplementation(libs.robolectric)
    testImplementation(platform(libs.compose.bom))
    testImplementation(libs.compose.ui.test.junit4)
    androidTestImplementation(libs.androidx.test.runner)
    androidTestImplementation(libs.androidx.test.junit)
    androidTestImplementation(libs.uiautomator)
}
