import groovy.json.JsonSlurper
import java.util.Properties

plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.compose)
}

android {
    namespace = "sh.kizer.golive"
    compileSdk {
        version = release(37)
    }

    defaultConfig {
        applicationId = "sh.kizer.golive"
        // Android 12+: BLUETOOTH_SCAN with neverForLocation, no location permission.
        minSdk {
            version = release(31)
        }
        targetSdk {
            version = release(37)
        }
        versionCode = 1
        versionName = "0.1.0"
    }

    // Release signing: the upload key named in keystore.properties (kept out
    // of git: storeFile, storePassword, keyAlias, keyPassword). Without it,
    // release builds are signed with the debug key.
    val keystoreFile = rootProject.file("keystore.properties")
    signingConfigs {
        if (keystoreFile.exists()) {
            create("upload") {
                val keystore = Properties().apply { keystoreFile.inputStream().use { load(it) } }
                storeFile = rootProject.file(keystore.getProperty("storeFile"))
                storePassword = keystore.getProperty("storePassword")
                keyAlias = keystore.getProperty("keyAlias")
                keyPassword = keystore.getProperty("keyPassword")
            }
        }
    }

    buildTypes {
        release {
            signingConfig = signingConfigs.findByName("upload") ?: signingConfigs.getByName("debug")
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
        }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    buildFeatures {
        compose = true
    }
    testOptions {
        unitTests.all {
            // VectorsTest runs the cases golive-server's tests run too.
            val vectors = rootProject.file("../shared/vectors")
            it.systemProperty("vectors", vectors.absolutePath)
            it.inputs.dir(vectors).withPathSensitivity(PathSensitivity.RELATIVE)
        }
    }
}

// The constants shared with golive-server (bands, AQI, buckets, colours…),
// generated into Spec.kt from ../shared/spec.json.
val generateSpec = tasks.register<GenerateSpec>("generateSpec") {
    spec.set(rootProject.layout.projectDirectory.file("../shared/spec.json"))
    outputDir.set(layout.buildDirectory.dir("generated/spec"))
}

androidComponents {
    onVariants { variant ->
        variant.sources.kotlin?.addGeneratedSourceDirectory(generateSpec, GenerateSpec::outputDir)
    }
}

kotlin {
    compilerOptions {
        optIn.addAll("androidx.compose.material3.ExperimentalMaterial3Api")
    }
}

dependencies {
    implementation(libs.androidx.core.ktx)
    implementation(libs.androidx.activity.compose)
    implementation(platform(libs.androidx.compose.bom))
    implementation(libs.androidx.compose.ui)
    implementation(libs.androidx.compose.foundation)
    implementation(libs.androidx.compose.material3)
    implementation(libs.androidx.compose.material.icons.core)
    implementation(libs.androidx.lifecycle.viewmodel.compose)
    implementation(libs.androidx.lifecycle.runtime.compose)
    implementation(libs.androidx.compose.ui.tooling.preview)
    implementation(libs.androidx.work.runtime.ktx)
    // QR scanning for pairing with golive-server; Google Play services draws
    // the scanner, so the app needs no camera permission.
    implementation(libs.play.services.code.scanner)
    // The scanner brings fragment 1.0.0, too old for registerForActivityResult.
    implementation(libs.androidx.fragment)
    debugImplementation(libs.androidx.compose.ui.tooling)
    testImplementation(libs.junit)
    // Android's org.json is a stub in JVM tests; ServerData's tests need the real one.
    testImplementation(libs.org.json)
}

/** Writes shared/spec.json as Kotlin: `object Spec` in sh.kizer.golive. */
abstract class GenerateSpec : DefaultTask() {
    @get:InputFile
    @get:PathSensitive(PathSensitivity.NONE)
    abstract val spec: RegularFileProperty

    @get:OutputDirectory
    abstract val outputDir: DirectoryProperty

    @Suppress("UNCHECKED_CAST")
    @TaskAction
    fun generate() {
        val root = JsonSlurper().parse(spec.get().asFile) as Map<String, Any?>
        fun map(v: Any?) = v as Map<String, Any?>
        fun list(v: Any?) = v as List<Any?>
        fun str(v: Any?): String = "\"" + (v as String).flatMap {
            when (it) {
                '\\', '"', '$' -> listOf('\\', it)
                '\n' -> listOf('\\', 'n')
                else -> listOf(it)
            }
        }.joinToString("") + "\""
        fun num(v: Any?): String = (v as Number).toDouble().toString()
        fun long(v: Any?): String = (v as Number).toLong().toString() + "L"
        fun int(v: Any?): String = (v as Number).toInt().toString()
        fun argb(v: Any?): String = "0xFF" + (v as String).removePrefix("#").uppercase()
        fun colours(v: Any?) = list(v).joinToString(", ") { argb(it) }

        val levels = list(root["levels"]).map(::map)
        val metrics = list(root["metrics"]).map(::map).joinToString(",\n") { m ->
            val bands = list(m["bands"]).map(::map).joinToString(",\n") { b ->
                val upTo = b["up_to"]?.let(::num) ?: "Double.MAX_VALUE"
                val level = "Level." + (b["level"] as String).uppercase()
                "            Band($upTo, $level, ${str(b["label"])}, ${b["range"]?.let(::str) ?: "\"\""}, ${b["aqi"]?.let(::str) ?: "null"})"
            }
            "        MetricSpec(${str(m["key"])}, ${str(m["label"])}, ${str(m["unit"])}, ${int(m["decimals"])}, " +
                "${m["guidance"]?.let(::str) ?: "null"}, listOf(\n$bands\n        ))"
        }
        val trends = map(root["trends"])
        val pairing = map(root["pairing"])
        val palette = map(root["palette"])
        val code = buildString {
            appendLine("// Generated by the generateSpec task from shared/spec.json. Don't edit.")
            appendLine("package sh.kizer.golive")
            appendLine()
            appendLine("internal object Spec {")
            appendLine("    class MetricSpec(val key: String, val label: String, val unit: String, val decimals: Int, val guidance: String?, val bands: List<Band>)")
            appendLine("    val LEVEL_KEYS = listOf(${levels.joinToString(", ") { str(it["key"]) }})")
            appendLine("    val LEVEL_COLORS = listOf(${levels.joinToString(", ") { argb(it["color"]) }})")
            appendLine("    val METRICS = listOf(\n$metrics,\n    )")
            appendLine("    val AQI_PM25 = listOf(${list(root["aqi_pm25"]).joinToString(", ") { s -> "doubleArrayOf(" + list(s).joinToString(", ") { num(it) } + ")" }})")
            appendLine("    const val REPEAT_GAP_MS = ${long(root["repeat_gap_ms"])}")
            appendLine("    const val DUPLICATE_WINDOW_MS = ${long(root["duplicate_window_ms"])}")
            appendLine("    const val DAILY_MAX_WEIGHT_MS = ${long(root["daily_max_weight_ms"])}")
            appendLine("    val RANGES = listOf(${list(trends["ranges"]).map(::map).joinToString(", ") { "Triple(${str(it["key"])}, ${str(it["label"])}, ${long(it["span_ms"])})" }})")
            appendLine("    val NICE_BUCKETS_MS = listOf(${list(trends["nice_buckets_ms"]).joinToString(", ") { long(it) }})")
            appendLine("    const val TARGET_POINTS = ${int(trends["target_points"])}")
            appendLine("    const val GAP_BUCKETS = ${long(trends["gap_buckets"])}")
            appendLine("    const val GAP_MIN_MS = ${long(trends["gap_min_ms"])}")
            appendLine("    const val CSV_HEADER = ${str(root["csv_header"])}")
            appendLine("    const val PAIR_LINK = ${str(pairing["link"])}")
            appendLine("    const val PAIR_VERSION = ${int(pairing["version"])}")
            appendLine("    const val TOKEN_PREFIX = ${str(pairing["token_prefix"])}")
            appendLine("    const val TOKEN_HEX_DIGITS = ${int(pairing["token_hex_digits"])}")
            appendLine("    const val NAME_MAX = ${int(pairing["name_max"])}")
            appendLine("    val RECEIVERS_LIGHT = listOf(${colours(map(palette["receivers"])["light"])})")
            appendLine("    val RECEIVERS_DARK = listOf(${colours(map(palette["receivers"])["dark"])})")
            appendLine("    const val MIXED_LIGHT = ${argb(map(palette["mixed"])["light"])}")
            appendLine("    const val MIXED_DARK = ${argb(map(palette["mixed"])["dark"])}")
            appendLine("    val SEQUENTIAL_LIGHT = listOf(${colours(map(palette["sequential"])["light"])})")
            appendLine("    val SEQUENTIAL_DARK = listOf(${colours(map(palette["sequential"])["dark"])})")
            appendLine("}")
        }
        val out = outputDir.get().asFile.resolve("sh/kizer/golive/Spec.kt")
        out.parentFile.mkdirs()
        out.writeText(code)
    }
}
