import javax.inject.Inject
import org.gradle.process.ExecOperations

plugins { id("com.android.application") }

android {
    namespace = "be.valuya.judas.tv"
    compileSdk = 36
    ndkVersion = "28.2.13676358"

    defaultConfig {
        applicationId = "be.valuya.judas.tv"
        minSdk = 26
        targetSdk = 36
        versionCode = 1
        versionName = "0.2.0"
    }
    buildTypes {
        release {
            // For one's own television: there is no store to sign for.
            signingConfig = signingConfigs.getByName("debug")
        }
    }
}

/** The Rust side, for the processors of televisions and of the emulator. */
abstract class BuildRust @Inject constructor(private val exec: ExecOperations) : DefaultTask() {
    @get:Internal abstract val workspace: DirectoryProperty
    @get:Internal abstract val ndk: DirectoryProperty
    @get:OutputDirectory abstract val output: DirectoryProperty

    @TaskAction
    fun build() {
        exec.exec {
            workingDir = workspace.get().asFile
            environment("ANDROID_NDK_HOME", ndk.get().asFile.path)
            commandLine(
                "cargo", "ndk", "-t", "armeabi-v7a", "-t", "arm64-v8a", "-t", "x86_64", "-P", "26",
                "-o", output.get().asFile.path, "build", "--release", "-p", "judas-android",
            )
        }
    }
}

/** TP-Link's signing keys, when this computer has them. They end up in the APK: do not publish it. */
abstract class CopyKeys : DefaultTask() {
    @get:InputFiles abstract val keys: ConfigurableFileCollection
    @get:OutputDirectory abstract val output: DirectoryProperty

    @TaskAction
    fun copy() {
        val target = output.file("tapo-app.json").get().asFile
        target.delete()
        val source = keys.files.singleOrNull { it.exists() }
        if (source == null) logger.warn("No signing keys: only the password sign-in will work")
        else source.copyTo(target)
    }
}

val buildRust = tasks.register<BuildRust>("buildRust") {
    workspace = rootProject.layout.projectDirectory.dir("..")
    ndk = androidComponents.sdkComponents.ndkDirectory
    outputs.upToDateWhen { false } // Cargo knows better.
}
val copyKeys = tasks.register<CopyKeys>("copyKeys") {
    keys.from(
        providers.environmentVariable("JUDAS_APP_KEYS")
            .orElse(providers.systemProperty("user.home").map { "$it/.config/judas/tapo-app.json" }),
    )
}
androidComponents.onVariants { variant ->
    variant.sources.jniLibs?.addGeneratedSourceDirectory(buildRust, BuildRust::output)
    variant.sources.assets?.addGeneratedSourceDirectory(copyKeys, CopyKeys::output)
}
