// Run in a macOS GUI session with STOLOGY_DATA_DIR set to a fresh temporary directory.
// No microphone or network is used. Clipboard assertions use a private pasteboard.
#import "../../native/speech/SpeechInput.m"
#import "../../native/speech/SpeechSettings.m"

static NSUInteger checks;
static void check(BOOL ok, NSString *name) {
    if (!ok) {
        fprintf(stderr, "FAIL: %s\n", name.UTF8String);
        exit(1);
    }
    ++checks;
}
static NSData *payload(NSString *text) {
    return [NSJSONSerialization dataWithJSONObject:@{@"text":text} options:0 error:NULL];
}
static NSHTTPURLResponse *status(NSInteger code) {
    return [[NSHTTPURLResponse alloc] initWithURL:[NSURL URLWithString:@"https://api.openai.com/v1/audio/transcriptions"]
        statusCode:code HTTPVersion:@"HTTP/1.1" headerFields:nil];
}
static void exercise(NSWindow *window, NSTextView *text) {
    STSpeechInput *input = [STSpeechInput new];
    [input setValue:window forKey:@"window"];
    [input show:@"전사 중…" animate:YES];
    NSView *indicator = window.contentView.subviews.lastObject;
    [input finish:nil];
    check(!indicator.superview && ![input valueForKey:@"indicator"], @"dismiss progress silently");
    [input finish:transcriptionError(401)];
    check([[input valueForKey:@"indicator"] superview] == window.contentView, @"show failure in window");

    NSPasteboard *board = [NSPasteboard pasteboardWithUniqueName];
    [board setString:@"sentinel" forType:NSPasteboardTypeString];
    [window makeFirstResponder:text];
    text.string = @"앞뒤";
    text.selectedRange = NSMakeRange(1, 0);
    STSpeechDestination *(^destination)(void) = ^{ return [[STSpeechDestination alloc] initWithWindow:window]; };
    check(deliverResponse(payload(@" 녹음 "), status(200), nil, destination(), board) == nil, @"silent insertion");
    check([text.string isEqualToString:@"앞 녹음 뒤"], @"insert Korean at caret");
    check([[board stringForType:NSPasteboardTypeString] isEqualToString:@"sentinel"], @"keep clipboard on insert");

    text.selectedRange = NSMakeRange(2, 2);
    deliverResponse(payload(@"메모"), status(200), nil, destination(), board);
    check([text.string isEqualToString:@"앞 메모 뒤"], @"replace selection");

    STSpeechDestination *moved = destination();
    text.selectedRange = NSMakeRange(0, 0);
    deliverResponse(payload(@"복사"), status(200), nil, moved, board);
    check([[board stringForType:NSPasteboardTypeString] isEqualToString:@"복사"], @"copy when caret moves");
    STSpeechDestination *changed = destination();
    text.string = @"새 노트";
    text.selectedRange = NSMakeRange(0, 0);
    deliverResponse(payload(@"이전 요청"), status(200), nil, changed, board);
    check([text.string isEqualToString:@"새 노트"], @"do not overwrite a reused editor");
    check([[board stringForType:NSPasteboardTypeString] isEqualToString:@"이전 요청"], @"copy changed editor result");

    text.editable = NO;
    deliverResponse(payload(@"읽기 전용"), status(200), nil, destination(), board);
    check([[board stringForType:NSPasteboardTypeString] isEqualToString:@"읽기 전용"], @"copy with read-only focus");
    [window makeFirstResponder:nil];
    check(deliverResponse(payload(@"캐럿 없음"), status(200), nil, destination(), board) == nil, @"silent copy");
    check([[board stringForType:NSPasteboardTypeString] isEqualToString:@"캐럿 없음"], @"copy without a caret");

    for (NSTextField *field in @[[NSTextField textFieldWithString:@"제목"], [NSSecureTextField new]]) {
        field.frame = NSMakeRect(0, 4, 200, 25);
        [window.contentView addSubview:field];
        [window makeFirstResponder:field];
        [(NSTextView *)field.currentEditor setSelectedRange:NSMakeRange(0, 0)];
        deliverResponse(payload(@"입력"), status(200), nil, destination(), board);
        if ([field isKindOfClass:NSSecureTextField.class]) {
            check(field.stringValue.length == 0, @"never insert into password fields");
            check([[board stringForType:NSPasteboardTypeString] isEqualToString:@"입력"], @"password focus falls back to pasteboard");
        } else {
            check([field.stringValue isEqualToString:@"입력제목"], @"insert into the shared field editor");
        }
    }
    NSInteger revision = board.changeCount;
    deliverResponse(payload(@" "), status(200), nil, destination(), board);
    deliverResponse([NSData data], status(200), nil, destination(), board);
    check(deliverResponse(payload(@"secret error detail"), status(401), nil, destination(), board) != nil, @"visible failure");
    check(board.changeCount == revision, @"empty, malformed and unsuccessful responses preserve clipboard");

    uint8_t sample[] = {0, 0, 1, 0};
    STSpeechRecording *recording = [STSpeechRecording new];
    [recording setValue:[NSMutableData dataWithBytes:sample length:sizeof(sample)] forKey:@"pcm"];
    NSData *wav = recording.waveFile;
    check(wav.length == 48 && memcmp(wav.bytes, "RIFF", 4) == 0 &&
        memcmp((const char *)wav.bytes + 36, "data", 4) == 0, @"WAV framing");
    NSURLRequest *request = transcriptionRequest(wav, @"synthetic-key", @"gpt-transcribe");
    check([request.URL.absoluteString isEqualToString:@"https://api.openai.com/v1/audio/transcriptions"], @"fixed HTTPS endpoint");
    check([[request valueForHTTPHeaderField:@"Authorization"] isEqualToString:@"Bearer synthetic-key"], @"bearer header");
    NSData *body = request.HTTPBody;
    check([body rangeOfData:wav options:0 range:NSMakeRange(0, body.length)].location != NSNotFound, @"WAV in multipart body");
    check([body rangeOfData:[@"synthetic-key" dataUsingEncoding:NSUTF8StringEncoding] options:0 range:NSMakeRange(0, body.length)].location == NSNotFound, @"no credential in payload");

    // Never read, change or delete an existing key.
    check([profile() hasPrefix:NSTemporaryDirectory()] && STSpeechReadKey(NULL) == errSecItemNotFound, @"fresh isolated Keychain account");
    check(saveKey(@"synthetic-key") == errSecSuccess, @"create Keychain item");
    check(saveKey(@"synthetic-replacement") == errSecSuccess, @"replace Keychain item");
    NSString *value = nil;
    check(STSpeechReadKey(&value) == errSecSuccess && [value isEqualToString:@"synthetic-replacement"], @"read isolated Keychain item");
    check(SecItemDelete((__bridge CFDictionaryRef)keyQuery()) == errSecSuccess, @"delete Keychain item");
    check(STSpeechReadKey(NULL) == errSecItemNotFound, @"key removed");
    [board releaseGlobally];
}

int main(void) {
    @autoreleasepool {
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyRegular];
        NSWindow *window = [[NSWindow alloc] initWithContentRect:NSMakeRect(0, 0, 520, 280)
            styleMask:NSWindowStyleMaskTitled backing:NSBackingStoreBuffered defer:NO];
        window.title = @"음성 입력 검증";
        NSTextView *text = [[NSTextView alloc] initWithFrame:NSMakeRect(10, 60, 480, 180)];
        [window.contentView addSubview:text];
        [window center];
        [window makeKeyAndOrderFront:nil];
        [NSApp activateIgnoringOtherApps:YES];
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, NSEC_PER_SEC / 2), dispatch_get_main_queue(), ^{
            exercise(window, text);
            printf("%lu speech checks passed\n", (unsigned long)checks);
            fflush(stdout);
            [NSApp terminate:nil];
        });
        [NSApp run];
    }
    return 0;
}
