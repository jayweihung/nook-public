pluginManagement {
    repositories {
        google()
        mavenCentral()
        gradlePluginPortal()
    }
}
dependencyResolutionManagement {
    repositories {
        google()
        mavenCentral()
    }
}
rootProject.name = "Nook"
include(":app")
// 錄音、一直聊、念稿：QuarkTech 同一份
include(":voice")
project(":voice").projectDir = file("../vendor/common/android/voice")
