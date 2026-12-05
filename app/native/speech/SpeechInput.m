#import "Speech.h"
#import <AVFoundation/AVFoundation.h>

typedef NS_ENUM(NSInteger, STSpeechPhase) {
    STIdle, STAuthorizing, STRecording, STAwaitingSend, STTranscribing
};

@interface STSpeechIndicator : NSView
@property(nonatomic, copy) NSString *message;
@property(nonatomic) BOOL animated;
@property(nonatomic) CGFloat level;
@end

@implementation STSpeechIndicator
- (NSView *)hitTest:(NSPoint)point { return nil; }
- (void)drawRect:(NSRect)dirtyRect {
    NSRect pill = NSInsetRect(self.bounds, 1, 1);
    NSBezierPath *shape = [NSBezierPath bezierPathWithRoundedRect:pill xRadius:19 yRadius:19];
    [[NSColor colorWithSRGBRed:.19 green:.14 blue:.32 alpha:.96] setFill];
    [shape fill];
    [[NSColor colorWithSRGBRed:.75 green:.66 blue:.96 alpha:.8] setStroke];
    [shape stroke];
    NSFont *font = [NSFont systemFontOfSize:12 weight:NSFontWeightMedium];
    NSDictionary *style = @{NSFontAttributeName:font, NSForegroundColorAttributeName:NSColor.whiteColor};
    NSSize size = [self.message sizeWithAttributes:style];
    CGFloat x = (NSWidth(pill) - size.width) / 2;
    if (self.animated) {
        x += 28;
        CGFloat phase = NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceMotion
            ? 0 : NSProcessInfo.processInfo.systemUptime * 5;
        for (int wave = 0; wave < 3; ++wave) {
            NSBezierPath *path = [NSBezierPath bezierPath];
            path.lineWidth = 1.7;
            for (int i = 0; i <= 45; ++i) {
                CGFloat t = i / 45.0;
                CGFloat y = NSMidY(pill) + sin(M_PI * t) * (3 + 10 * self.level)
                    * sin(t * 2 * M_PI + phase + wave * 1.2);
                NSPoint p = NSMakePoint(x - 55 + i, y);
                if (i) [path lineToPoint:p]; else [path moveToPoint:p];
            }
            [[NSColor colorWithSRGBRed:.72 + .08 * wave green:.6 + .08 * wave blue:1 alpha:.9] setStroke];
            [path stroke];
        }
    }
    [self.message drawAtPoint:NSMakePoint(x, (NSHeight(pill) - size.height) / 2) withAttributes:style];
}
@end

// The field editor is shared among controls. Check both it and its owner again on delivery.
static NSTextView *editableResponder(NSWindow *window) {
    NSResponder *responder = window.firstResponder;
    if (![responder isKindOfClass:NSTextView.class]) return nil;
    NSTextView *text = (NSTextView *)responder;
    if (!text.editable || text.hiddenOrHasHiddenAncestor || text.hasMarkedText ||
        text.selectedRange.location == NSNotFound ||
        [text.delegate isKindOfClass:NSSecureTextField.class]) return nil;
    return text;
}

// The last transcript placed in a text view, kept until that view's owner takes it.
static __weak NSTextView *deliveredEditor;
static NSString *deliveredText;
static double deliveredSeconds;
static int deliveredPauses;

@interface STSpeechDestination : NSObject
@property(nonatomic) double seconds;
@property(nonatomic) int pauses;
- (instancetype)initWithWindow:(NSWindow *)window;
- (BOOL)insert:(NSString *)text;
@end
@implementation STSpeechDestination {
    __weak NSWindow *_window;
    __weak NSTextView *_editor;
    __weak id _owner;
    NSRange _selection;
    id _observation;
    BOOL _changed;
}
- (instancetype)initWithWindow:(NSWindow *)window {
    self = [super init];
    if (!self) return nil;
    _window = window;
    _editor = editableResponder(window);
    if (_editor) {
        _owner = _editor.delegate;
        _selection = _editor.selectedRange;
        __weak STSpeechDestination *weakSelf = self;
        _observation = [NSNotificationCenter.defaultCenter
            addObserverForName:NSTextStorageDidProcessEditingNotification object:_editor.textStorage
            queue:nil usingBlock:^(NSNotification *note) {
                if ([(NSTextStorage *)note.object editedMask] & NSTextStorageEditedCharacters)
                    [weakSelf invalidate];
            }];
    }
    return self;
}
- (void)invalidate { _changed = YES; }
- (BOOL)insert:(NSString *)text {
    NSTextView *editor = _editor;
    if (!editor || _changed || !NSApp.active || NSApp.keyWindow != _window ||
        editableResponder(_window) != editor || editor.delegate != _owner ||
        !NSEqualRanges(editor.selectedRange, _selection)) return NO;
    // Go through TextKit so undo, the Markdown editor and field delegates see a regular edit.
    [editor insertText:text replacementRange:NSMakeRange(NSNotFound, 0)];
    if (_changed) {
        deliveredEditor = editor;
        deliveredText = [text copy];
        deliveredSeconds = _seconds;
        deliveredPauses = _pauses;
    }
    return _changed;
}
- (void)dealloc {
    if (_observation) [NSNotificationCenter.defaultCenter removeObserver:_observation];
}
@end

static NSMutableURLRequest *transcriptionRequest(NSData *audio, NSString *key, NSString *model) {
    NSURL *url = [NSURL URLWithString:@"https://api.openai.com/v1/audio/transcriptions"];
    NSMutableURLRequest *request = [NSMutableURLRequest requestWithURL:url];
    request.HTTPMethod = @"POST";
    [request setValue:[@"Bearer " stringByAppendingString:key] forHTTPHeaderField:@"Authorization"];
    NSString *boundary = NSUUID.UUID.UUIDString;
    [request setValue:[@"multipart/form-data; boundary=" stringByAppendingString:boundary] forHTTPHeaderField:@"Content-Type"];
    NSString *prefix = [NSString stringWithFormat:
        @"--%@\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\n%@\r\n"
         "--%@\r\nContent-Disposition: form-data; name=\"file\"; filename=\"speech.wav\"\r\n"
         "Content-Type: audio/wav\r\n\r\n", boundary, model, boundary];
    NSMutableData *body = [[prefix dataUsingEncoding:NSUTF8StringEncoding] mutableCopy];
    [body appendData:audio];
    [body appendData:[[NSString stringWithFormat:@"\r\n--%@--\r\n", boundary] dataUsingEncoding:NSUTF8StringEncoding]];
    request.HTTPBody = body;
    return request;
}

static NSString *transcriptionError(NSInteger status) {
    switch (status) {
        case 401: case 403: return @"OpenAI API 키와 모델 접근 권한을 확인해 주세요.";
        case 429: return @"OpenAI API 사용 한도나 결제 상태를 확인해 주세요.";
        case 404: return @"도우미 설정에서 다른 전사 모델을 선택해 주세요.";
        case 413: return @"녹음이 너무 길어요. 나눠서 입력해 주세요.";
        default: return @"OpenAI에서 전사하지 못했어요. 잠시 후 다시 시도해 주세요.";
    }
}

static NSString *deliverResponse(NSData *data, NSURLResponse *response, NSError *error,
                                 STSpeechDestination *destination, NSPasteboard *board) {
    if (error) return @"전사 요청에 실패했어요. 네트워크 연결을 확인해 주세요.";
    NSInteger code = [(NSHTTPURLResponse *)response statusCode];
    if (code < 200 || code >= 300) return transcriptionError(code);
    id result = data ? [NSJSONSerialization JSONObjectWithData:data options:0 error:NULL] : nil;
    id text = [result isKindOfClass:NSDictionary.class] ? result[@"text"] : nil;
    if (![text isKindOfClass:NSString.class] ||
        ![text stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet].length)
        return @"인식된 음성이 없어요.";
    if ([destination insert:text]) return nil;
    [board clearContents];
    return [board setString:text forType:NSPasteboardTypeString]
        ? nil : @"클립보드에 복사하지 못했어요.";
}

@interface STSpeechInput : NSObject <NSURLSessionTaskDelegate, NSMenuItemValidation>
@end
@implementation STSpeechInput {
    STSpeechPhase _phase;
    STSpeechRecording *_recording;
    STSpeechIndicator *_indicator;
    NSTimer *_animation;
    NSTimer *_dismiss;
    __weak NSWindow *_window;
}
- (instancetype)init {
    self = [super init];
    if (self) {
        [NSNotificationCenter.defaultCenter addObserver:self selector:@selector(windowClosing:)
            name:NSWindowWillCloseNotification object:nil];
    }
    return self;
}
- (void)windowClosing:(NSNotification *)notification {
    if (notification.object != _window) return;
    _window = nil;
    if (_phase == STRecording || _phase == STAwaitingSend || _phase == STAuthorizing)
        [self finish:@""];
}
- (BOOL)worksWhenModal { return YES; }
- (BOOL)validateMenuItem:(NSMenuItem *)item {
    return NSApp.keyWindow && _phase != STTranscribing && _phase != STAuthorizing;
}
- (void)show:(NSString *)message animate:(BOOL)animate {
    [_dismiss invalidate];
    [_indicator removeFromSuperview];
    NSView *root = _window.contentView;
    if (!root) return;
    _indicator = [[STSpeechIndicator alloc] init];
    _indicator.message = message;
    _indicator.animated = animate;
    _indicator.accessibilityElement = YES;
    _indicator.accessibilityRole = NSAccessibilityStaticTextRole;
    _indicator.accessibilityLabel = message;
    CGFloat width = [message sizeWithAttributes:@{NSFontAttributeName:[NSFont systemFontOfSize:12 weight:NSFontWeightMedium]}].width;
    width = ceil(width) + (animate ? 94 : 40);
    _indicator.frame = NSMakeRect(floor((NSWidth(root.bounds) - width) / 2), 24, width, 38);
    _indicator.autoresizingMask = NSViewMinXMargin | NSViewMaxXMargin | NSViewMaxYMargin;
    [root addSubview:_indicator];
    NSAccessibilityPostNotificationWithUserInfo(root, NSAccessibilityAnnouncementRequestedNotification,
        @{NSAccessibilityAnnouncementKey:message, NSAccessibilityPriorityKey:@(NSAccessibilityPriorityMedium)});
    if (animate && !_animation) {
        _animation = [NSTimer timerWithTimeInterval:.04 repeats:YES block:^(__unused NSTimer *timer) { [self tick]; }];
        [NSRunLoop.mainRunLoop addTimer:_animation forMode:NSRunLoopCommonModes];
    }
}
- (void)tick {
    if (_phase == STRecording && (_recording.full || _recording.failed)) {
        [_recording stop];
        _phase = STAwaitingSend;
        [self show:(_recording.full ? @"10분 녹음 완료 · ⌘E로 전사" : @"녹음 중단 · ⌘E로 여기까지 전사") animate:NO];
        [_animation invalidate];
        _animation = nil;
    }
    _indicator.level = _phase == STRecording ? _recording.level : .35;
    _indicator.needsDisplay = YES;
}
- (void)finish:(NSString *)message {
    _phase = STIdle;
    [_animation invalidate];
    _animation = nil;
    [_recording stop];
    _recording = nil;
    if (!message.length) {
        [_dismiss invalidate];
        _dismiss = nil;
        [_indicator removeFromSuperview];
        _indicator = nil;
        return;
    }
    [self show:message animate:NO];
    _dismiss = [NSTimer timerWithTimeInterval:5 repeats:NO block:^(__unused NSTimer *timer) {
        [self->_indicator removeFromSuperview];
        self->_indicator = nil;
    }];
    [NSRunLoop.mainRunLoop addTimer:_dismiss forMode:NSRunLoopCommonModes];
}
- (void)beginCapture {
    if (!_window.visible || !NSApp.active) {
        [self finish:@"음성 입력을 시작하려면 다시 ⌘E를 눌러 주세요."];
        return;
    }
    _recording = [[STSpeechRecording alloc] init];
    if (![_recording start]) {
        [self finish:@"마이크를 열지 못했어요. 입력 장치를 확인해 주세요."];
        return;
    }
    _phase = STRecording;
    [self show:@"듣는 중   ⌘E" animate:YES];
}
- (void)toggle:(id)sender {
    if (NSApp.currentEvent.type == NSEventTypeKeyDown && NSApp.currentEvent.isARepeat) return;
    if (_phase == STTranscribing || _phase == STAuthorizing) return;
    if (_phase == STRecording || _phase == STAwaitingSend) {
        [self sendRecording];
        return;
    }
    _window = NSApp.keyWindow;
    if (!_window) return;
    OSStatus status = STSpeechReadKey(NULL);
    if (status != errSecSuccess) {
        [self finish:status == errSecItemNotFound ? @"AI 설정 → 도우미 설정에서 음성 전사 API 키를 저장해 주세요."
                                                 : @"키체인 접근 권한을 확인해 주세요."];
        return;
    }
    AVAuthorizationStatus permission = [AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio];
    if (permission == AVAuthorizationStatusAuthorized) {
        [self beginCapture];
    } else if (permission == AVAuthorizationStatusNotDetermined) {
        _phase = STAuthorizing;
        [self show:@"마이크 권한 확인 중" animate:NO];
        [AVCaptureDevice requestAccessForMediaType:AVMediaTypeAudio completionHandler:^(BOOL allowed) {
            dispatch_async(dispatch_get_main_queue(), ^{
                if (self->_phase != STAuthorizing) return;
                if (allowed) [self beginCapture];
                else [self finish:@"시스템 설정 → 개인정보 보호 및 보안 → 마이크에서 허용해 주세요."];
            });
        }];
    } else {
        [self finish:@"시스템 설정 → 개인정보 보호 및 보안 → 마이크에서 허용해 주세요."];
    }
}
// Never follow a redirect with the credential or recorded audio.
- (void)URLSession:(NSURLSession *)session task:(NSURLSessionTask *)task
    willPerformHTTPRedirection:(NSHTTPURLResponse *)response newRequest:(NSURLRequest *)request
    completionHandler:(void (^)(NSURLRequest *))completionHandler {
    completionHandler(nil);
}
- (void)sendRecording {
    STSpeechDestination *destination = [[STSpeechDestination alloc] initWithWindow:NSApp.keyWindow];
    [_recording stop];
    double seconds = 0;
    int pauses = 0;
    [_recording measureSpeech:&seconds pauses:&pauses];
    destination.seconds = seconds;
    destination.pauses = pauses;
    NSData *audio = _recording.waveFile;
    _recording = nil;
    if (!audio.length) { [self finish:@"녹음된 음성이 없어요. 마이크를 확인해 주세요."]; return; }
    NSString *key = nil;
    if (STSpeechReadKey(&key) != errSecSuccess) { [self finish:@"도우미 설정에서 키체인과 API 키를 확인해 주세요."]; return; }
    _phase = STTranscribing;
    [self show:@"전사 중…" animate:YES];
    NSURLSessionConfiguration *config = NSURLSessionConfiguration.ephemeralSessionConfiguration;
    config.URLCache = nil;
    config.URLCredentialStorage = nil;
    config.HTTPCookieStorage = nil;
    config.timeoutIntervalForResource = 180;
    NSURLSession *session = [NSURLSession sessionWithConfiguration:config delegate:self delegateQueue:NSOperationQueue.mainQueue];
    NSURLRequest *request = transcriptionRequest(audio, key, STSpeechModel());
    [[session dataTaskWithRequest:request completionHandler:^(NSData *data, NSURLResponse *response, NSError *error) {
        [self finish:deliverResponse(data, response, error, destination, NSPasteboard.generalPasteboard)];
    }] resume];
    [session finishTasksAndInvalidate];
}
@end

void STSpeechAddMenu(NSMenu *menu) {
    static STSpeechInput *input;
    input = [[STSpeechInput alloc] init];
    NSMenuItem *item = [[NSMenuItem alloc] initWithTitle:@"음성 입력 시작 · 전사" action:@selector(toggle:) keyEquivalent:@"e"];
    item.keyEquivalentModifierMask = NSEventModifierFlagCommand;
    item.target = input;
    [menu addItem:item];
}

// Hand the last transcript placed in `view` to its owner once. Returns 0 when there is none.
// The caller frees `*text`.
int STSpeechTakeDelivery(const void *view, double *seconds, int *pauses, char **text) {
    NSTextView *editor = deliveredEditor;
    if (!editor || !deliveredText || (__bridge const void *)editor != view) return 0;
    *seconds = deliveredSeconds;
    *pauses = deliveredPauses;
    *text = strdup(deliveredText.UTF8String ?: "");
    deliveredEditor = nil;
    deliveredText = nil;
    return 1;
}
