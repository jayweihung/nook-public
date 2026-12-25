import org.jetbrains.kotlin.gradle.dsl.JvmTarget

// 右下角的人物（Natasha、老師）：common-avatar 畫好的每一幀貼到 View。只靠 Android SDK，怎麼跟 Rust 拿那一幀由 App 給。
plugins {
    id("com.android.library")
}

android {
    namespace = "org.quarktech.avatar"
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
