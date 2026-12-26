plugins {
    alias(libs.plugins.kotlin.jvm)
    alias(libs.plugins.kotlin.serialization)
}

kotlin {
    compilerOptions { allWarningsAsErrors.set(true) }
}

java {
    sourceCompatibility = JavaVersion.VERSION_17
    targetCompatibility = JavaVersion.VERSION_17
}

dependencies {
    api(libs.coroutines.core)
    api(libs.serialization.json)
    testImplementation(libs.junit)
    testImplementation(libs.coroutines.test)
}

tasks.test {
    // Test vectors shared with the PC side.
    val vectors = rootProject.file("../docs/vectors.json")
    inputs.file(vectors)
    systemProperty("linkable.vectors", vectors.absolutePath)
    maxParallelForks = 4
    // Programs of the PC side for RealPcTest, which is skipped without them, and the length of FreshnessSimulationTest.
    for (name in listOf("linkable.daemon", "linkable.cli", "linkable.simulation")) providers.gradleProperty(name).orNull?.let { systemProperty(name, it) }
}
