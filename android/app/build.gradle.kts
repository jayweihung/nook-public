import org.jetbrains.kotlin.gradle.dsl.JvmTarget

plugins {
    id("com.android.application")
}

fun git(vararg args: String): String =
    providers.exec { commandLine("git", *args); isIgnoreExitValue = true }.standardOutput.asText.get().trim()

android {
    namespace = "org.quarktech.nook"
    compileSdk = 37
    defaultConfig {
        applicationId = "org.quarktech.nook"
        minSdk = 30
        targetSdk = 37
        // 版本跟著 git：第幾個 commit（新版一定比較大，Android 才肯蓋過去）＋短 sha，設定頁和「有新版」拿來比
        // 版號跟後端放的一樣是 0.1.<commit 數>（設定頁比第三段），後面接 commit
        versionCode = git("rev-list", "--count", "HEAD").toIntOrNull() ?: 1
        versionName = "0.1.$versionCode+" + git("rev-parse", "--short=7", "HEAD")
        ndk { abiFilters += "arm64-v8a" } // 真機和 Apple 晶片 Mac 的模擬器都是 arm64
    }
    // NativeNook 的 Java 宣告跟 Rust 放一起（crates/nook-jni）
    sourceSets["main"].java.srcDir("../../crates/nook-jni/java")
    // 金鑰存 Keystore（KeyVault）跟 qt-app 共用；是 .kt，要放 kotlin.srcDir（java.srcDir 的 .kt 不會編）
    sourceSets["main"].kotlin.srcDir("../../vendor/common/crates/auth/android")
    // 閱讀器頁面跟桌面版同一份 web/；只有 nook-jni 的 ASSETS 表裡的檔供應得出去，test-*（第 0 步的驗證頁）不打包
    sourceSets["main"].assets.srcDir("../../web")
    androidResources { ignoreAssetsPattern = "!.svn:!.git:!.ds_store:!*.scc:.*:<dir>_*:!CVS:!thumbs.db:!picasa.ini:!*~:!test-*" }
    sourceSets["main"].jniLibs.srcDir(layout.buildDirectory.dir("rust").get().asFile)
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

kotlin {
    compilerOptions { jvmTarget = JvmTarget.JVM_17 }
}

dependencies {
    testImplementation("junit:junit:4.13.2")
    implementation(project(":voice"))
    implementation(project(":pad"))
    // androidx 只用這兩樣：webkit（WebViewAssetLoader 的 appassets 網域、只准 appassets 來源的 bridge），
    // media3（影音：背景播放的前景服務、通知列和鎖屏控制、耳機拔掉暫停；平台的 MediaPlayer 這些都要自己做）。
    // 附圖拍照用的 FileProvider 在它們帶進來的 androidx.core 裡
    implementation("androidx.webkit:webkit:1.14.0")
    implementation("androidx.media3:media3-exoplayer:1.8.0")
    implementation("androidx.media3:media3-session:1.8.0")
}

// libnook_jni.so：每次都叫 cargo（沒改就幾秒）；Rust 一律編 release，debug 版的 .so 又大又慢
val buildRust by tasks.registering(Exec::class) {
    val out = layout.buildDirectory.dir("rust").get().asFile
    commandLine("bash", rootProject.file("build-rust.sh").path, out.path, "release")
}
tasks.named("preBuild") { dependsOn(buildRust) }
