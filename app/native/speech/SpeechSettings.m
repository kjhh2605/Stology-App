#import "Speech.h"

static NSString *profile(void) {
    return NSProcessInfo.processInfo.environment[@"STOLOGY_DATA_DIR"].stringByStandardizingPath ?: @"default";
}

static NSMutableDictionary *keyQuery(void) {
    return [@{(__bridge id)kSecClass: (__bridge id)kSecClassGenericPassword,
              (__bridge id)kSecAttrService: @"app.stology.local.speech.openai",
              (__bridge id)kSecAttrAccount: profile()} mutableCopy];
}

OSStatus STSpeechReadKey(NSString **key) {
    NSMutableDictionary *query = keyQuery();
    if (!key) return SecItemCopyMatching((__bridge CFDictionaryRef)query, NULL);
    query[(__bridge id)kSecReturnData] = @YES;
    CFTypeRef result = NULL;
    OSStatus status = SecItemCopyMatching((__bridge CFDictionaryRef)query, &result);
    NSData *data = CFBridgingRelease(result);
    if (status == errSecSuccess) {
        *key = [[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding];
        if (!(*key).length) return errSecDecode;
    }
    return status;
}

static OSStatus saveKey(NSString *key) {
    NSMutableDictionary *query = keyQuery();
    NSDictionary *value = @{(__bridge id)kSecValueData: [key dataUsingEncoding:NSUTF8StringEncoding]};
    OSStatus status = SecItemUpdate((__bridge CFDictionaryRef)query, (__bridge CFDictionaryRef)value);
    if (status != errSecItemNotFound) return status;
    [query addEntriesFromDictionary:value];
    query[(__bridge id)kSecAttrLabel] = @"Stology 음성 입력 · OpenAI";
    return SecItemAdd((__bridge CFDictionaryRef)query, NULL);
}

NSArray<NSString *> *STSpeechModels(void) {
    return @[@"gpt-transcribe", @"gpt-4o-mini-transcribe", @"gpt-4o-transcribe", @"whisper-1"];
}
static NSString *modelPreference(void) {
    return [@"StologySpeechModel." stringByAppendingString:profile()];
}
NSString *STSpeechModel(void) {
    NSString *saved = [NSUserDefaults.standardUserDefaults stringForKey:modelPreference()];
    return saved && [STSpeechModels() containsObject:saved] ? saved : STSpeechModels().firstObject;
}

@interface STSpeechSettings : NSView <NSTextFieldDelegate>
@end
@implementation STSpeechSettings {
    NSSecureTextField *_key;
    NSTextField *_status;
    NSButton *_save;
    NSButton *_remove;
}
- (instancetype)initWithFrame:(NSRect)frame {
    self = [super initWithFrame:frame];
    if (!self) return nil;
    NSPopUpButton *models = [[NSPopUpButton alloc] initWithFrame:NSMakeRect(0, 72, NSWidth(frame), 26) pullsDown:NO];
    [models addItemsWithTitles:STSpeechModels()];
    [models selectItemWithTitle:STSpeechModel()];
    models.accessibilityLabel = @"음성 전사 모델";
    models.target = self;
    models.action = @selector(changeModel:);
    [self addSubview:models];

    CGFloat buttonWidth = 94, gap = 8;
    CGFloat removeX = NSWidth(frame) - buttonWidth;
    CGFloat saveX = removeX - gap - buttonWidth;
    _key = [[NSSecureTextField alloc] initWithFrame:NSMakeRect(2, 33, saveX - gap - 2, 26)];
    _key.bezelStyle = NSTextFieldRoundedBezel;
    _key.placeholderString = @"OpenAI API 키";
    _key.accessibilityLabel = @"OpenAI API 키";
    _key.delegate = self;
    [self addSubview:_key];

    _save = [self keyButton:@"키 저장" symbol:@"checkmark" action:@selector(save:) x:saveX width:buttonWidth];
    _save.bezelColor = NSColor.controlAccentColor;
    _save.contentTintColor = NSColor.whiteColor;
    _save.toolTip = @"입력한 API 키를 키체인에 저장해요.";
    _save.enabled = NO;
    _remove = [self keyButton:@"키 삭제" symbol:@"trash" action:@selector(remove:) x:removeX width:buttonWidth];
    _remove.hasDestructiveAction = YES;
    _remove.toolTip = @"키체인에서 음성 전사용 API 키를 삭제해요.";

    _status = [NSTextField labelWithString:@""];
    _status.frame = NSMakeRect(2, 3, NSWidth(frame) - 4, 18);
    _status.font = [NSFont systemFontOfSize:11];
    _status.textColor = NSColor.secondaryLabelColor;
    [self addSubview:_status];
    [self refresh];
    return self;
}
- (NSButton *)keyButton:(NSString *)title symbol:(NSString *)symbol action:(SEL)action
                      x:(CGFloat)x width:(CGFloat)width {
    NSButton *button = [NSButton buttonWithTitle:title target:self action:action];
    button.frame = NSMakeRect(x, 31, width, 30);
#if __MAC_OS_X_VERSION_MAX_ALLOWED >= 260000
    // Match theme::button's runtime guard without adding a compiler-rt version check.
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wunguarded-availability-new"
    if (NSClassFromString(@"NSGlassEffectView")) button.bezelStyle = NSBezelStyleGlass;
#pragma clang diagnostic pop
#endif
    button.font = [NSFont systemFontOfSize:12 weight:NSFontWeightSemibold];
    button.image = [NSImage imageWithSystemSymbolName:symbol accessibilityDescription:nil];
    button.symbolConfiguration = [NSImageSymbolConfiguration configurationWithPointSize:12 weight:NSFontWeightMedium];
    button.imagePosition = NSImageLeading;
    button.accessibilityLabel = title;
    [self addSubview:button];
    return button;
}
- (void)controlTextDidChange:(NSNotification *)notification {
    _save.enabled = [_key.stringValue stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet].length > 0;
}
- (void)refresh {
    OSStatus status = STSpeechReadKey(NULL);
    _remove.enabled = status == errSecSuccess;
    _remove.contentTintColor = _remove.enabled ? NSColor.systemRedColor : NSColor.disabledControlTextColor;
    _status.stringValue = status == errSecSuccess ? @"키체인에 API 키가 저장되어 있어요."
        : status == errSecItemNotFound ? @"키를 저장하면 ⌘E로 음성 입력을 시작해요."
        : @"키체인 접근 권한을 확인해 주세요.";
}
- (void)changeModel:(NSPopUpButton *)sender {
    [NSUserDefaults.standardUserDefaults setObject:sender.titleOfSelectedItem forKey:modelPreference()];
}
- (void)save:(id)sender {
    NSString *key = [_key.stringValue stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet];
    if (!key.length || [key rangeOfCharacterFromSet:NSCharacterSet.whitespaceAndNewlineCharacterSet].location != NSNotFound ||
        [key rangeOfCharacterFromSet:NSCharacterSet.controlCharacterSet].location != NSNotFound) {
        _status.stringValue = @"공백 없는 API 키를 입력해 주세요.";
        return;
    }
    OSStatus status = saveKey(key);
    [self clearEntry];
    [self refresh];
    if (status != errSecSuccess) _status.stringValue = @"키를 저장하지 못했어요. 키체인 접근 권한을 확인해 주세요.";
}
- (void)remove:(id)sender {
    OSStatus status = SecItemDelete((__bridge CFDictionaryRef)keyQuery());
    [self clearEntry];
    [self refresh];
    if (status != errSecSuccess && status != errSecItemNotFound) _status.stringValue = @"키체인에서 키를 삭제하지 못했어요.";
}
- (void)viewDidHide { [super viewDidHide]; [self clearEntry]; }
- (void)clearEntry {
    _key.stringValue = @"";
    _save.enabled = NO;
}
@end

static __weak STSpeechSettings *currentSettings;
void STSpeechAddSettings(NSView *parent) {
    STSpeechSettings *controls = [[STSpeechSettings alloc] initWithFrame:NSMakeRect(16, 10, NSWidth(parent.bounds) - 32, 100)];
    [parent addSubview:controls];
    currentSettings = controls;
}
void STSpeechCloseSettings(void) { [currentSettings clearEntry]; }
