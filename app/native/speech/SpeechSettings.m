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

@interface STSpeechSettings : NSView
@end
@implementation STSpeechSettings {
    NSSecureTextField *_key;
    NSTextField *_status;
    NSButton *_remove;
}
- (instancetype)initWithFrame:(NSRect)frame {
    self = [super initWithFrame:frame];
    if (!self) return nil;
    NSPopUpButton *models = [[NSPopUpButton alloc] initWithFrame:NSMakeRect(0, 56, 376, 26) pullsDown:NO];
    [models addItemsWithTitles:STSpeechModels()];
    [models selectItemWithTitle:STSpeechModel()];
    models.accessibilityLabel = @"음성 전사 모델";
    models.target = self;
    models.action = @selector(changeModel:);
    [self addSubview:models];

    _key = [[NSSecureTextField alloc] initWithFrame:NSMakeRect(2, 28, 238, 23)];
    _key.placeholderString = @"OpenAI API 키";
    _key.accessibilityLabel = @"OpenAI API 키";
    [self addSubview:_key];
    NSButton *save = [NSButton buttonWithTitle:@"키 저장" target:self action:@selector(save:)];
    save.frame = NSMakeRect(241, 25, 67, 28);
    [self addSubview:save];
    _remove = [NSButton buttonWithTitle:@"키 삭제" target:self action:@selector(remove:)];
    _remove.frame = NSMakeRect(309, 25, 67, 28);
    [self addSubview:_remove];
    _status = [NSTextField labelWithString:@""];
    _status.frame = NSMakeRect(2, 3, 371, 18);
    _status.font = [NSFont systemFontOfSize:11];
    _status.textColor = NSColor.secondaryLabelColor;
    [self addSubview:_status];
    [self refresh];
    return self;
}
- (void)refresh {
    OSStatus status = STSpeechReadKey(NULL);
    _remove.enabled = status == errSecSuccess;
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
    _key.stringValue = @"";
    [self refresh];
    if (status != errSecSuccess) _status.stringValue = @"키를 저장하지 못했어요. 키체인 접근 권한을 확인해 주세요.";
}
- (void)remove:(id)sender {
    OSStatus status = SecItemDelete((__bridge CFDictionaryRef)keyQuery());
    _key.stringValue = @"";
    [self refresh];
    if (status != errSecSuccess && status != errSecItemNotFound) _status.stringValue = @"키체인에서 키를 삭제하지 못했어요.";
}
- (void)viewDidHide { [super viewDidHide]; _key.stringValue = @""; }
- (void)clearEntry { _key.stringValue = @""; }
@end

static __weak STSpeechSettings *currentSettings;
void STSpeechAddSettings(NSView *parent) {
    STSpeechSettings *controls = [[STSpeechSettings alloc] initWithFrame:NSMakeRect(104, 628, 378, 84)];
    [parent addSubview:controls];
    currentSettings = controls;
}
void STSpeechCloseSettings(void) { [currentSettings clearEntry]; }
