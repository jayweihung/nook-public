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
// 手寫板（#1300）和它用的畫圖：三個 App 同一份
include(":draw", ":pad")
project(":draw").projectDir = file("../vendor/common/android/draw")
project(":pad").projectDir = file("../vendor/common/android/pad")
