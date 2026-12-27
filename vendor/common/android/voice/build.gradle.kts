import org.jetbrains.kotlin.gradle.dsl.JvmTarget

// 錄音、一直聊、念稿（跟 Natasha、老師用聲音聊）。只靠 Android SDK，切句、聽寫、念稿的串流由 App 給。
plugins {
    id("com.android.library")
}

android {
    namespace = "org.quarktech.voice"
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

// 在 App 裡跑：gradlew :voice:testDebugUnitTest（不用模擬器）
dependencies { testImplementation("junit:junit:4.13.2") }
