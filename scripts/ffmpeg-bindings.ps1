<#
.SYNOPSIS
    Makes crow-render's FFmpeg bindings again (crates\render\src\ffmpeg\sys.rs), from the
    headers in vendor\ffmpeg\include.

.DESCRIPTION
    Only what CrowShell uses is let through (the lists below). The functions are not linked:
    their block is handed to the `functions!` macro (crates\render\src\ffmpeg\dll.rs), which
    makes a table of pointers that are looked up when a film is opened. Normal builds need
    neither libclang nor FFmpeg's DLLs; only this script does.

    Needs bindgen (`cargo install bindgen-cli`) and LLVM's libclang
    (C:\Program Files\LLVM\bin\libclang.dll).

.PARAMETER Ffmpeg
    The folder with FFmpeg's include folder. vendor\ffmpeg beside the workspace by default,
    CROWSHELL_FFMPEG_DIR's parent when that is set.
#>
param([string]$Ffmpeg = "")

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
if (-not $Ffmpeg) {
    $Ffmpeg = Join-Path $root "vendor\ffmpeg"
    if (-not (Test-Path "$Ffmpeg\include")) {
        # A worktree has no vendor folder of its own: the main checkout's.
        $main = (git -C $root rev-parse --path-format=absolute --git-common-dir) 2>$null
        if ($main) { $Ffmpeg = Join-Path (Split-Path -Parent $main) "vendor\ffmpeg" }
    }
}
if (-not (Test-Path "$Ffmpeg\include\libavcodec\avcodec.h")) {
    throw "FFmpeg's headers are not in $Ffmpeg\include: run scripts\get-ffmpeg.ps1"
}
if (-not $env:LIBCLANG_PATH -and (Test-Path "C:\Program Files\LLVM\bin\libclang.dll")) {
    $env:LIBCLANG_PATH = "C:\Program Files\LLVM\bin"
}

$functions = @(
    # avutil
    "avutil_version", "avutil_license", "av_log_set_level", "av_strerror", "av_malloc", "av_free",
    "av_strdup", "av_rescale_q",
    "av_frame_alloc", "av_frame_free", "av_frame_unref", "av_frame_ref", "av_frame_clone",
    "av_frame_get_buffer", "av_frame_get_side_data",
    "av_dict_get", "av_dict_set", "av_dict_free",
    "av_buffer_ref", "av_buffer_unref",
    "av_hwdevice_ctx_alloc", "av_hwdevice_ctx_init", "av_hwframe_transfer_data",
    "av_get_pix_fmt_name", "av_pix_fmt_desc_get", "av_get_sample_fmt_name",
    "av_get_bytes_per_sample", "av_sample_fmt_is_planar",
    "av_channel_layout_default", "av_channel_layout_uninit", "av_channel_layout_copy",
    "av_channel_layout_describe",
    "av_opt_set", "av_opt_set_int", "av_opt_set_q",
    "av_display_rotation_get",
    "av_color_space_name", "av_color_primaries_name", "av_color_transfer_name",
    "av_color_range_name", "av_chroma_location_name",
    # avcodec
    "avcodec_version", "avcodec_license",
    "avcodec_find_decoder", "avcodec_find_decoder_by_name", "avcodec_find_encoder",
    "avcodec_alloc_context3", "avcodec_free_context", "avcodec_open2",
    "avcodec_parameters_to_context", "avcodec_parameters_from_context",
    "avcodec_send_packet", "avcodec_receive_frame", "avcodec_send_frame",
    "avcodec_receive_packet", "avcodec_flush_buffers",
    "avcodec_get_hw_config", "avcodec_get_name", "avcodec_descriptor_get",
    "avcodec_profile_name", "avcodec_decode_subtitle2", "avsubtitle_free",
    "av_packet_alloc", "av_packet_free", "av_packet_unref", "av_packet_rescale_ts",
    "av_packet_side_data_get",
    # avformat
    "avformat_version", "avformat_network_init",
    "avformat_alloc_context", "avformat_open_input", "avformat_close_input",
    "avformat_find_stream_info", "av_read_frame", "avformat_seek_file", "avformat_flush",
    "av_guess_frame_rate",
    "avformat_alloc_output_context2", "avformat_new_stream", "avformat_free_context",
    "avio_open", "avio_closep", "avformat_write_header", "av_interleaved_write_frame",
    "av_write_trailer",
    # avfilter
    "avfilter_version", "avfilter_get_by_name", "avfilter_graph_alloc", "avfilter_graph_free",
    "avfilter_graph_create_filter", "avfilter_graph_parse_ptr", "avfilter_graph_config",
    "avfilter_inout_alloc", "avfilter_inout_free",
    "av_buffersrc_add_frame_flags", "av_buffersink_get_frame", "av_buffersink_get_time_base",
    # swresample
    "swresample_version", "swr_alloc_set_opts2", "swr_init", "swr_free", "swr_convert",
    "swr_get_delay",
    # swscale
    "swscale_version", "sws_getContext", "sws_scale", "sws_freeContext"
)
$types = @(
    "AVFormatContext", "AVStream", "AVCodecParameters", "AVCodecContext", "AVFrame", "AVPacket",
    "AVSubtitle", "AVSubtitleRect", "AVHWDeviceContext", "AVHWFramesContext",
    "AVMasteringDisplayMetadata", "AVContentLightMetadata", "AVPixFmtDescriptor",
    "AVIOInterruptCB", "AVChapter", "AVProgram", "AVDictionaryEntry", "SwsFlags"
)
$vars = @(
    "AV_PKT_FLAG_.*", "AVSEEK_FLAG_.*", "AVFMT_FLAG_.*", "AVFMT_NOFILE", "AVFMT_GLOBALHEADER", "AVIO_FLAG_.*",
    "AV_DICT_.*", "AV_CODEC_HW_CONFIG_METHOD_.*", "AV_BUFFERSRC_FLAG_.*", "AV_CODEC_FLAG_.*",
    "AV_PIX_FMT_FLAG_.*", "AV_DISPOSITION_.*", "FF_THREAD_.*", "AV_LOG_.*", "SWS_.*",
    "AV_OPT_SEARCH_.*", "AV_CH_.*", "AV_NUM_DATA_POINTERS", "AV_TIME_BASE", "AV_FRAME_FLAG_.*"
)

$header = Join-Path $root "crates\render\src\ffmpeg\ffmpeg.h"
$out = Join-Path $root "crates\render\src\ffmpeg\sys.rs"
$raw = Join-Path ([IO.Path]::GetTempPath()) "crow-ffmpeg-sys.rs"

$a = @(
    $header, "-o", $raw,
    "--rust-target", "1.85", "--rust-edition", "2024",
    "--no-layout-tests", "--no-doc-comments", "--merge-extern-blocks",
    "--no-prepend-enum-name", "--use-core", "--default-enum-style", "consts"
)
foreach ($f in $functions) { $a += @("--allowlist-function", "^$f$") }
foreach ($t in $types) { $a += @("--allowlist-type", "^$t$") }
foreach ($v in $vars) { $a += @("--allowlist-var", "^$v$") }
$a += @("--", "-I$Ffmpeg\include", "--target=x86_64-pc-windows-msvc")

& bindgen @a
if ($LASTEXITCODE -ne 0) { throw "bindgen failed" }

$text = [IO.File]::ReadAllText($raw)
$blocks = ([regex]::Matches($text, 'unsafe extern "C" \{|extern "C" \{')).Count
if ($blocks -ne 1) { throw "expected one block of functions, found $blocks" }
$text = $text -replace 'unsafe extern "C" \{|extern "C" \{', 'functions! {'
$top = @"
//! FFmpeg 9.1's C interface, as far as CrowShell uses it: made by bindgen from FFmpeg's
//! headers with `scripts\ffmpeg-bindings.ps1`; do not change it by hand. The functions are
//! not linked: `functions!` makes them a table of pointers that are looked up at run time.

#![allow(non_camel_case_types, non_snake_case, non_upper_case_globals, dead_code)]
#![allow(clippy::all, unsafe_op_in_unsafe_fn)]

use super::dll::functions;

"@
$whole = ($top + $text) -replace "`r`n", "`n"
[IO.File]::WriteAllText($out, $whole, (New-Object Text.UTF8Encoding $false))
Remove-Item $raw
# As `cargo fmt` keeps it.
rustfmt --edition 2024 $out
Write-Host "wrote $out"
