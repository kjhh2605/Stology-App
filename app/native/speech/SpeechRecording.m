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
// 30 ms windows. A window is voiced when it is clearly louder than the room's own
// noise, so the measure follows the microphone's level instead of a fixed loudness.
- (void)measureSpeech:(double *)seconds pauses:(int *)pauses {
    *seconds = 0;
    *pauses = 0;
    const NSUInteger window = sampleRate * 3 / 100;
    NSUInteger count = _pcm.length / sizeof(SInt16) / window;
    if (!count) return;
    const SInt16 *samples = _pcm.bytes;
    float *rms = malloc(count * sizeof(float));
    float *sorted = malloc(count * sizeof(float));
    for (NSUInteger w = 0; w < count; ++w) {
        double power = 0;
        for (NSUInteger i = 0; i < window; ++i) {
            double value = samples[w * window + i] / 32768.0;
            power += value * value;
        }
        rms[w] = sorted[w] = (float)sqrt(power / window);
    }
    qsort_b(sorted, count, sizeof(float), ^int(const void *a, const void *b) {
        float x = *(const float *)a, y = *(const float *)b;
        return x < y ? -1 : x > y;
    });
    float threshold = MAX(sorted[count / 10] * 2.5f, 0.008f);
    free(sorted);
    NSInteger first = -1, last = -1;
    for (NSUInteger w = 0; w < count; ++w) {
        if (rms[w] < threshold) continue;
        if (first < 0) first = (NSInteger)w;
        last = (NSInteger)w;
    }
    if (first >= 0) {
        *seconds = (double)(last - first + 1) * window / sampleRate;
        const NSUInteger longPause = 2 * sampleRate / window;
        NSUInteger silent = 0;
        for (NSInteger w = first; w <= last; ++w) {
            if (rms[w] < threshold) { ++silent; continue; }
            if (silent >= longPause) ++*pauses;
            silent = 0;
        }
    }
    free(rms);
}
- (void)dealloc { [self stop]; }
@end
