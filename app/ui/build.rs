fn main() {
    let dir = "../native/speech";
    println!("cargo:rerun-if-changed={dir}");
    cc::Build::new()
        .files(["SpeechRecording.m", "SpeechSettings.m", "SpeechInput.m"].map(|f| format!("{dir}/{f}")))
        .flag("-fobjc-arc")
        .compile("stology_speech");
    for framework in ["AppKit", "AudioToolbox", "AVFoundation", "Security"] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
}
