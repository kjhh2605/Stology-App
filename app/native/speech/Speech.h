#import <AppKit/AppKit.h>
#import <Security/Security.h>

// The controller reads levels on the main thread. Audio Queue collects PCM on its own thread.
@interface STSpeechRecording : NSObject
@property(nonatomic, readonly) CGFloat level;
@property(nonatomic, readonly) BOOL full;
@property(nonatomic, readonly) BOOL failed;
- (BOOL)start;
- (void)stop;
- (NSData *)waveFile;
// From the first to the last voiced moment, and silences of 2 s or more inside that span.
- (void)measureSpeech:(double *)seconds pauses:(int *)pauses;
@end

NSArray<NSString *> *STSpeechModels(void);
NSString *STSpeechModel(void);
OSStatus STSpeechReadKey(NSString **key);
