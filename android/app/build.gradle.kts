import java.util.Properties

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.plugin.compose")
}

// Criada por montar-android.ps1; sem ela dá para montar só a versão de testes.
val key = rootProject.file("chave.properties").takeIf { it.exists() }?.let { f -> Properties().apply { f.inputStream().use(::load) } }
val ver = Regex("""(?m)^version = "(\d+)\.(\d+)\.(\d+)"""").find(rootProject.file("../Cargo.toml").readText())!!.groupValues.drop(1).map(String::toInt)

android {
    namespace = "app.assistencia"
    compileSdk = 37
    defaultConfig {
        applicationId = "app.assistencia"
        minSdk = 28
        // A partir do 37 o Android exige outra permissão para falar com PCs da mesma rede Wi-Fi.
        targetSdk = 36
        versionCode = ver[0] * 10000 + ver[1] * 100 + ver[2]
        versionName = ver.joinToString(".")
        ndk { abiFilters += listOf("arm64-v8a", "x86_64") }
    }
    if (key != null) {
        signingConfigs.create("assistencia") {
            storeFile = rootProject.file("assistencia.jks")
            storePassword = key.getProperty("senha")
            keyAlias = "assistencia"
            keyPassword = key.getProperty("senha")
        }
    }
    buildTypes.named("release") {
        isMinifyEnabled = true
        isShrinkResources = true
        proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"))
        signingConfig = signingConfigs.findByName("assistencia")
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    buildFeatures.compose = true
    // As mesmas fontes, ícones e licenças do PC.
    sourceSets["main"].assets.directories.add("../../assets")
}

dependencies {
    implementation(platform("androidx.compose:compose-bom:2026.08.00"))
    implementation("androidx.compose.material3:material3")
    implementation("androidx.activity:activity-compose:1.13.0")
}
