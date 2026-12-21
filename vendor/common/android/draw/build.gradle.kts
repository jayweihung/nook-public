import org.jetbrains.kotlin.gradle.dsl.JvmTarget

// common-chart 的圖形（wire 的 byte[]）畫到 Android Canvas：FrameReader 讀、CanvasPainter 畫、wireMeasurer 量字。
// qt-app 和 Nook 共用（#311）；只靠 Android SDK，不碰 qt-app 的 NativeChart、NativeCore。
plugins {
    id("com.android.library")
}

android {
    namespace = "org.quarktech.qt.draw"
    compileSdk = 37
    defaultConfig { minSdk = 30 }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

kotlin {
    compilerOptions { jvmTarget = JvmTarget.JVM_17 }
}
