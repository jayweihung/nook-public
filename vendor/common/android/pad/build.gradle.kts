import org.jetbrains.kotlin.gradle.dsl.JvmTarget

// 手寫板的 View（#1300）。板子本身在 crates/pad-jni：App 的 JNI 函式庫要依賴它，載好才開板子。
plugins {
    id("com.android.library")
}

android {
    namespace = "org.quarktech.pad"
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

dependencies { implementation(project(":draw")) }
