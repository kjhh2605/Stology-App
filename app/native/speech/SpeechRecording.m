#import "Speech.h"
#import <AudioToolbox/AudioToolbox.h>

static const UInt32 sampleRate = 16000;
static const NSUInteger maxBytes = 16000 * 2 * 60 * 10;

@implementation STSpeechRecording {
    AudioQueueRef _queue;
    NSMutableData *_pcm;
    CGFloat _level;
    BOOL _full;
    BOOL _failed;
}
- (CGFloat)level { @synchronized(self) { return _level; } }
- (BOOL)full { @synchronized(self) { return _full; } }
- (BOOL)failed { @synchronized(self) { return _failed; } }

static void receiveAudio(void *context, AudioQueueRef queue, AudioQueueBufferRef buffer,
                         const AudioTimeStamp * __unused time, __unused UInt32 packets,
                         const AudioStreamPacketDescription * __unused descriptions) {
    STSpeechRecording *recording = (__bridge STSpeechRecording *)context;
    @synchronized(recording) {
        if (!recording->_queue) return;
        NSUInteger size = MIN(buffer->mAudioDataByteSize, maxBytes - recording->_pcm.length);
        [recording->_pcm appendBytes:buffer->mAudioData length:size];
        const SInt16 *samples = buffer->mAudioData;
        double power = 0;
        NSUInteger count = size / sizeof(*samples);
        for (NSUInteger i = 0; i < count; ++i) {
            double value = samples[i] / 32768.0;
            power += value * value;
        }
        recording->_level = MIN(1.0, sqrt(power / MAX(count, 1)) * 7);
        recording->_full = recording->_pcm.length == maxBytes;
        if (!recording->_full && AudioQueueEnqueueBuffer(queue, buffer, 0, NULL) != noErr)
            recording->_failed = YES;
    }
}

- (BOOL)start {
    AudioStreamBasicDescription format = {
        .mSampleRate = sampleRate, .mFormatID = kAudioFormatLinearPCM,
        .mFormatFlags = kLinearPCMFormatFlagIsSignedInteger | kLinearPCMFormatFlagIsPacked,
        .mBytesPerPacket = 2, .mFramesPerPacket = 1, .mBytesPerFrame = 2,
        .mChannelsPerFrame = 1, .mBitsPerChannel = 16
    };
    _pcm = [NSMutableData data];
    if (AudioQueueNewInput(&format, receiveAudio, (__bridge void *)self,
                           NULL, NULL, 0, &_queue) != noErr)
        return NO;
    for (int i = 0; i < 4; ++i) {
        AudioQueueBufferRef buffer;
        if (AudioQueueAllocateBuffer(_queue, 1024, &buffer) != noErr ||
            AudioQueueEnqueueBuffer(_queue, buffer, 0, NULL) != noErr) {
            [self stop];
            return NO;
        }
    }
    if (AudioQueueStart(_queue, NULL) == noErr) return YES;
    [self stop];
    return NO;
}

- (void)stop {
    AudioQueueRef queue;
    @synchronized(self) {
        queue = _queue;
        _queue = NULL;
    }
    if (queue) {
        AudioQueueStop(queue, true);
        AudioQueueDispose(queue, true);
    }
}

- (NSData *)waveFile {
    if (!_pcm.length) return nil;
    UInt32 size = (UInt32)_pcm.length;
    // PCM RIFF on macOS (little endian). Mono signed 16-bit, 16 kHz.
    UInt32 header[] = { CFSwapInt32HostToBig('RIFF'), size + 36, CFSwapInt32HostToBig('WAVE'),
        CFSwapInt32HostToBig('fmt '), 16, (1u << 16) | 1, sampleRate, sampleRate * 2,
        (16u << 16) | 2, CFSwapInt32HostToBig('data'), size };
    NSMutableData *wav = [NSMutableData dataWithBytes:header length:sizeof(header)];
    [wav appendData:_pcm];
    return wav;
}
- (void)dealloc { [self stop]; }
@end
