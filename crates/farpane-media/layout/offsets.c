/* Prints where FFmpeg keeps the fields that farpane-media writes itself, as the
 * compiler sees them in FFmpeg's headers. Compile with MSVC (cl), with the
 * `include` folder of the FFmpeg build as /I, and check the numbers against
 * src/layout.rs and the offsets asserted in src/ffmpeg.rs. Not part of the build.
 *
 *   cl /nologo /I <ffmpeg>/include offsets.c /Fe:offsets.exe
 *
 * For Linux, with GCC, in FFmpeg's configured source:
 *
 *   gcc -I. offsets.c -o offsets
 */
#include <stddef.h>
#include <stdio.h>
#include <libavcodec/avcodec.h>
#include <libavutil/frame.h>

int main(void) {
    printf("libavcodec major %d\n", LIBAVCODEC_VERSION_MAJOR);
    printf("AVCodecContext.hw_device_ctx %zu\n", offsetof(AVCodecContext, hw_device_ctx));
    printf("AVCodecContext.hwaccel_flags %zu\n", offsetof(AVCodecContext, hwaccel_flags));
    printf("AVCodecContext.get_format %zu\n", offsetof(AVCodecContext, get_format));
    printf("AVFrame.data %zu\n", offsetof(AVFrame, data));
    printf("AVFrame.linesize %zu\n", offsetof(AVFrame, linesize));
    printf("AVFrame.width %zu\n", offsetof(AVFrame, width));
    printf("AVFrame.height %zu\n", offsetof(AVFrame, height));
    printf("AVFrame.format %zu\n", offsetof(AVFrame, format));
    printf("AVFrame.pts %zu\n", offsetof(AVFrame, pts));
    return 0;
}
