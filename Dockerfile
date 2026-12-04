# syntax=docker/dockerfile:1

FROM debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0 AS runtime

ENV LD_LIBRARY_PATH="/opt/rocm/lib:/usr/local/lib:/usr/local/lib/x86_64-linux-gnu/:/usr/local/lib/vapoursynth:/usr/local/lib/python3.13/dist-packages/vapoursynth"

# Trixie's Mesa predates recent GPUs (e.g. Intel Panther Lake, which it only
# exposes behind INTEL_FORCE_PROBE), leaving Vship on llvmpipe. Install the
# backported Mesa Vulkan drivers for current AMD and Intel hardware, here so
# that no layer keeps a second, superseded copy of Mesa.
RUN --mount=type=cache,target=/var/cache/apt,sharing=locked \
    --mount=type=cache,target=/var/lib/apt,sharing=locked \
    apt-get update && apt-get install -y ca-certificates gnupg wget && \
    echo "deb http://deb.debian.org/debian trixie-backports main" \
        > /etc/apt/sources.list.d/trixie-backports.list && \
    mkdir -p /etc/apt/keyrings && \
    wget -qO- https://repo.radeon.com/rocm/rocm.gpg.key | \
        gpg --dearmor > /etc/apt/keyrings/rocm.gpg && \
    echo "deb [signed-by=/etc/apt/keyrings/rocm.gpg] https://repo.radeon.com/rocm/apt/7.2.4 noble main" \
        > /etc/apt/sources.list.d/rocm.list && \
    printf '%s\n' 'Package: *' 'Pin: origin "repo.radeon.com"' 'Pin-Priority: 600' \
        > /etc/apt/preferences.d/rocm-pin && \
    apt-get update && apt-get install -y \
    alien \
    clinfo \
    libass9 \
    libfftw3-bin \
    libgomp1 \
    libpython3.13 \
    libvdpau1 \
    libvulkan1 \
    libva2 \
    libva-drm2 \
    libxcb1 \
    mkvtoolnix \
    ocl-icd-libopencl1 \
    python3 \
    rocm-hip-runtime \
    xxhash && \
    apt-get install -y -t trixie-backports mesa-vulkan-drivers

FROM rust:slim-trixie@sha256:391b75c3f92c9be38199a8c5b93a4e05394f1b33e288aac99f327706f918a578 AS rustbuild
WORKDIR /sav1n
RUN --mount=type=cache,target=/var/cache/apt,sharing=locked \
    --mount=type=cache,target=/var/lib/apt,sharing=locked \
    apt-get update && apt-get install -y make fd-find
COPY src/ src/
COPY docs/ docs/
COPY Cargo.toml .
COPY Cargo.lock .
ENV RUSTFLAGS "-Zsanitizer=address"
ENV RUSTDOCFLAGS "-Zsanitizer=address"
RUN rustup install nightly
RUN rustup toolchain install nightly --component rust-src
RUN --mount=type=cache,target=/usr/local/cargo/git/db \
    --mount=type=cache,target=/usr/local/cargo/registry/ \
    cargo +nightly test --locked -Zbuild-std --target x86_64-unknown-linux-gnu

ENV RUSTFLAGS "-C target-cpu=x86-64-v3"
RUN --mount=type=cache,target=/usr/local/cargo/git/db \
    --mount=type=cache,target=/usr/local/cargo/registry/ \
    cargo build --release --locked

FROM runtime AS build
RUN --mount=type=cache,target=/var/cache/apt,sharing=locked \
    --mount=type=cache,target=/var/lib/apt,sharing=locked \
    apt-get update && apt-get install -y \
    autoconf \
    automake \
    build-essential \
    cmake \
    git \
    libass-dev \
    libboost-dev \
    libboost-filesystem-dev \
    libfftw3-dev \
    libfreetype-dev \
    libtool \
    libva-dev \
    libvdpau-dev \
    nasm \
    ninja-build \
    ocl-icd-opencl-dev \
    perl \
    pkg-config \
    python3-dev \
    python3-pip \
    texinfo \
    wget \
    libxxhash-dev \
    yasm \
    zlib1g-dev

RUN --mount=type=cache,target=/root/.cache/pip \
    pip3 --no-cache-dir install --break-system-packages "cython>=3.3" meson setuptools sphinx

ENV CFLAGS "-O3 -march=x86-64-v3 -fPIC"
ENV CXXFLAGS "-O3 -march=x86-64-v3 -fPIC"

FROM build AS vapoursynth
RUN mkdir -p /vapoursynth/dependencies && git clone https://github.com/sekrit-twc/zimg -b master --depth=1 /vapoursynth/dependencies/zimg
WORKDIR /vapoursynth/dependencies/zimg
RUN git submodule update --init --recursive
RUN ./autogen.sh  && \
    ./configure --enable-x86simd --disable-static --enable-shared --with-plugindir=/usr/local/lib/vapoursynth || cat config.log && \
    make && \
    make install

RUN git clone https://github.com/vapoursynth/vapoursynth.git --depth=1 -b R82 /vapoursynth/build
WORKDIR /vapoursynth/build
RUN meson setup /vapoursynth/vs-build --prefix=/usr/local --buildtype=release \
    -Dpython.purelibdir=/usr/local/lib/python3.13/dist-packages \
    -Dpython.platlibdir=/usr/local/lib/python3.13/dist-packages && \
    meson compile -C /vapoursynth/vs-build && \
    meson install -C /vapoursynth/vs-build

RUN mkdir -p /usr/local/include/vapoursynth && \
    cp /usr/local/lib/python3.13/dist-packages/vapoursynth/include/*.h /usr/local/include/vapoursynth/ && \
    printf '%s\n' \
    'prefix=/usr/local' \
    'exec_prefix=${prefix}' \
    'libdir=/usr/local/lib' \
    'includedir=/usr/local/lib/python3.13/dist-packages/vapoursynth/include' \
    '' \
    'Name: vapoursynth' \
    'Description: A frameserver for the 21st century' \
    'Version: 82' \
    'Cflags: -I${includedir}' \
    > /usr/local/lib/pkgconfig/vapoursynth.pc && \
    printf '%s\n' \
    '#!/bin/sh' \
    'exec /usr/local/lib/python3.13/dist-packages/vapoursynth/vspipe "$@"' \
    > /usr/local/bin/vspipe && \
    chmod +x /usr/local/bin/vspipe

RUN mkdir -p /usr/local/lib/vapoursynth /usr/local/lib/python3/dist-packages/vapoursynth && \
    ln -sfn /usr/local/lib/vapoursynth /usr/local/lib/python3/dist-packages/vapoursynth/plugins && \
    printf '%s\n' \
    '#!/bin/sh' \
    'exec python3 -m vapoursynth "$@"' \
    > /usr/local/bin/vapoursynth && \
    chmod +x /usr/local/bin/vapoursynth

FROM vapoursynth AS aliceports
RUN git clone https://github.com/AliceTeaParty/vapoursynth-api4-wheels.git /alice && \
    git -C /alice checkout 0b16c23ddfa15a3dcb72f17007f1ffd9b44b100e

FROM vapoursynth AS miscfilters
RUN git clone https://github.com/vapoursynth/vs-miscfilters-obsolete.git --depth=1 -b master /vs-misc
WORKDIR /vs-misc
RUN meson build && \
    ninja -C build

FROM vapoursynth AS removegrain
RUN git clone https://github.com/vapoursynth/vs-removegrain.git --depth=1 -b master /removegrain
WORKDIR /removegrain
RUN meson build && \
    ninja -C build

FROM vapoursynth AS vivtc
RUN git clone https://github.com/vapoursynth/vivtc.git --depth=1 -b master /vivtc
WORKDIR /vivtc
RUN meson build && \
    ninja -C build

FROM vapoursynth AS addgrain
RUN git clone https://github.com/HomeOfVapourSynthEvolution/VapourSynth-AddGrain.git --depth=1 -b master /addgrain
WORKDIR /addgrain
RUN meson build && \
    ninja -C build && \
    ninja -C build install

FROM vapoursynth AS vcas
RUN git clone https://github.com/HomeOfVapourSynthEvolution/VapourSynth-CAS.git --depth=1 -b master /cas
WORKDIR /cas
RUN meson build && \
    ninja -C build && \
    ninja -C build install

FROM vapoursynth AS dct
RUN git clone https://github.com/HomeOfVapourSynthEvolution/VapourSynth-DCTFilter.git --depth=1 -b master /dct
WORKDIR /dct
RUN meson build && \
    ninja -C build && \
    ninja -C build install

FROM vapoursynth AS deblock
RUN git clone https://github.com/HomeOfVapourSynthEvolution/VapourSynth-Deblock.git --depth=1 -b master /deblock
WORKDIR /deblock
RUN meson build && \
    ninja -C build && \
    ninja -C build install

FROM aliceports AS dfttest
WORKDIR /alice/plugins/vapoursynth-dfttest
RUN meson build && \
    ninja -C build && \
    ninja -C build install

FROM vapoursynth AS eedi3
RUN git clone https://github.com/HomeOfVapourSynthEvolution/VapourSynth-EEDI3.git --depth=1 -b master /eedi3
WORKDIR /eedi3
RUN sed -i '1i #include <cfloat>' EEDI3/EEDI3.cpp EEDI3/EEDI3_SSE4.cpp EEDI3/EEDI3_AVX2.cpp && \
    meson build && \
    ninja -C build && \
    ninja -C build install

FROM vapoursynth AS fft3dfilter
RUN git clone https://github.com/myrsloik/VapourSynth-FFT3DFilter.git --depth=1 -b master /fft3dfilter
WORKDIR /fft3dfilter
RUN meson build && \
    ninja -C build && \
    ninja -C build install

FROM vapoursynth AS fmtconv
RUN git clone https://github.com/AmusementClub/fmtconv.git --depth=1 -b master /fmtconv
WORKDIR /fmtconv/build/unix
RUN ./autogen.sh && \
    ./configure && \
    make

FROM vapoursynth AS knlmeanscl
RUN git clone https://github.com/Jaded-Encoding-Thaumaturgy/vapoursynth-knlmeanscl.git --depth=1 -b master /knlmeanscl
WORKDIR /knlmeanscl
RUN meson build && \
    ninja -C build

FROM vapoursynth AS mvtools
RUN git clone https://github.com/dubhater/vapoursynth-mvtools.git --depth=1 -b master /mvtools
WORKDIR /mvtools
RUN sed -i 's/#include <cmath>/#include <cmath>\n#include <math.h>/' src/MVDepan.cpp && \
    meson build && \
    ninja -C build

FROM aliceports AS nnedi3cl
WORKDIR /alice/plugins/vapoursynth-nnedi3cl
RUN meson build && \
    ninja -C build && \
    ninja -C build install && \
    mkdir -p /usr/local/share/NNEDI3CL && \
    cp NNEDI3CL/nnedi3_weights.bin /usr/local/share/NNEDI3CL/

FROM vapoursynth AS sangnom
RUN git clone https://github.com/dubhater/vapoursynth-sangnom.git --depth=1 -b master /sangnom
WORKDIR /sangnom
RUN meson build && \
    ninja -C build

FROM vapoursynth AS ttempsmooth
RUN git clone https://github.com/HomeOfVapourSynthEvolution/VapourSynth-TTempSmooth.git --depth=1 -b master /ttempsmooth
WORKDIR /ttempsmooth
RUN meson build && \
    ninja -C build

FROM vapoursynth AS znedi3
RUN git clone https://github.com/sekrit-twc/znedi3.git -n /znedi3
WORKDIR /znedi3
RUN git checkout 34b2aa9f5d10c31775469b7a358f1ff52375ed1e && \
    git submodule init && \
    git submodule update --recursive
RUN make x86=1

FROM vapoursynth AS havsfunc
RUN git clone https://github.com/dubhater/vapoursynth-adjust.git --depth=1 -b master /adjust
RUN mv /adjust/adjust.py /usr/local/lib/python3.13/dist-packages

RUN git clone https://github.com/AmusementClub/mvsfunc.git --depth=1 -b mod /mvsfunc
RUN mv /mvsfunc/mvsfunc.py /usr/local/lib/python3.13/dist-packages

RUN git clone https://github.com/mawen1250/VapourSynth-script.git --depth=1 -b master /nnedi3_resample
RUN mv /nnedi3_resample/nnedi3_resample.py /usr/local/lib/python3.13/dist-packages

RUN git clone https://github.com/Irrational-Encoding-Wizardry/vsutil.git --depth=1 -b master /vsutil
RUN mv /vsutil/vsutil /usr/local/lib/python3.13/dist-packages

RUN --mount=type=cache,target=/root/.cache/pip \
    pip3 --no-cache-dir install --break-system-packages --no-deps --target /vspython \
    havsfunc \
    vsjetpack \
    jetpytools \
    numpy \
    psutil \
    rich \
    markdown-it-py \
    mdurl \
    typing_extensions \
    vapoursynth-akarin \
    vapoursynth-vszip

COPY --from=addgrain /usr/local/lib/vapoursynth /usr/local/lib/vapoursynth
COPY --from=vcas /usr/local/lib/vapoursynth /usr/local/lib/vapoursynth
COPY --from=dct /usr/local/lib/vapoursynth /usr/local/lib/vapoursynth
COPY --from=deblock /usr/local/lib/vapoursynth /usr/local/lib/vapoursynth
COPY --from=dfttest /alice/plugins/vapoursynth-dfttest/build/*.so /usr/local/lib/vapoursynth
COPY --from=eedi3 /usr/local/lib/vapoursynth /usr/local/lib/vapoursynth
COPY --from=fft3dfilter /usr/local/lib/vapoursynth /usr/local/lib/vapoursynth
COPY --from=fmtconv /fmtconv/build/unix/.libs/*.so /usr/local/lib/vapoursynth
COPY --from=knlmeanscl /knlmeanscl/build/*.so /usr/local/lib/vapoursynth
COPY --from=mvtools /mvtools/build/*.so /usr/local/lib/vapoursynth
COPY --from=nnedi3cl /alice/plugins/vapoursynth-nnedi3cl/build/*.so /usr/local/lib/vapoursynth
COPY --from=sangnom /sangnom/build/*.so /usr/local/lib/vapoursynth
COPY --from=ttempsmooth /ttempsmooth/build/*.so /usr/local/lib/vapoursynth
COPY --from=znedi3 /znedi3/*.so /usr/local/lib/vapoursynth
COPY --from=znedi3 /znedi3/nnedi3_weights.bin /usr/local/lib/vapoursynth

FROM build AS aom
# Pin a release: aom main is not always buildable.
ARG AOM_VERSION=v3.15.3
RUN git clone https://aomedia.googlesource.com/aom --depth=1 -b "${AOM_VERSION}" /aom
WORKDIR /aom_build
RUN cmake -DBUILD_SHARED_LIBS=1 -DCMAKE_BUILD_TYPE=Release /aom && \
    make && \
    make install

FROM build AS dav1d
WORKDIR /dav1d
RUN git -C dav1d pull 2> /dev/null || git clone --depth 1 https://code.videolan.org/videolan/dav1d.git && \
    mkdir -p dav1d/build && \
    cd dav1d/build && \
    meson setup -Denable_tools=false --default-library=static ..  && \
    ninja && \
    ninja install

FROM build AS opus
WORKDIR /opus
RUN git -C opus pull 2> /dev/null || git clone --depth 1 https://github.com/xiph/opus.git && \
    cd opus && \
    ./autogen.sh && \
    ./configure && \
    make && \
    make install

FROM build AS vmaf
WORKDIR /vmaf
RUN wget https://github.com/Netflix/vmaf/archive/v3.2.1.tar.gz && \
    tar xvf v3.2.1.tar.gz
RUN mkdir -p vmaf-3.2.1/libvmaf/build &&\
    cd vmaf-3.2.1/libvmaf/build && \
    meson setup -Denable_tests=false -Denable_docs=false --buildtype=release .. && \
    ninja -v 2>&1 && \
    ninja install

FROM build AS vpx
RUN git -C libvpx pull 2> /dev/null || git clone --depth 1 https://chromium.googlesource.com/webm/libvpx.git && \
    cd libvpx && \
    ./configure --disable-unit-tests --enable-vp9-highbitdepth --enable-shared --enable-tools --as=yasm --enable-vp9 && \
    make && \
    make install

FROM build AS x265
RUN git clone --depth=1 -b 4.3 https://github.com/Multicorewareinc/x265.git /x265
WORKDIR /x265/build/linux
RUN cmake -G "Unix Makefiles" \
    -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_INSTALL_PREFIX=/usr/local \
    -DENABLE_SHARED=ON \
    -DENABLE_CLI=ON \
    -DHIGH_BIT_DEPTH=ON \
    /x265/source && \
    make && \
    make install


FROM build AS ffmpeg

COPY --from=aom /usr/local/include /usr/local/include
COPY --from=aom /usr/local/lib /usr/local/lib

COPY --from=dav1d /usr/local/include /usr/local/include
COPY --from=dav1d /usr/local/lib /usr/local/lib

COPY --from=opus /usr/local/include /usr/local/include
COPY --from=opus /usr/local/lib /usr/local/lib

COPY --from=vapoursynth /usr/local/include /usr/local/include
COPY --from=vapoursynth /usr/local/lib /usr/local/lib

COPY --from=vmaf /usr/local/include /usr/local/include
COPY --from=vmaf /usr/local/lib /usr/local/lib

COPY --from=vpx /usr/local/include /usr/local/include
COPY --from=vpx /usr/local/lib /usr/local/lib

COPY --from=x265 /usr/local/include /usr/local/include
COPY --from=x265 /usr/local/lib /usr/local/lib

WORKDIR /ffmpeg
RUN git clone --branch 'n9.1' https://github.com/FFmpeg/FFmpeg.git --depth 1 ffmpeg  && \
    cd ffmpeg && \
    ./configure \
    --disable-doc \
    --disable-static \
    --enable-shared \
    --enable-pic \
    --extra-libs="-lpthread -lm" \
    --ld="g++" \
    --enable-gpl \
    --enable-libaom \
    --enable-libass \
    --enable-libfreetype \
    --enable-libopus \
    --enable-libdav1d \
    --enable-libvmaf \
    --enable-libvpx \
    --enable-libx265 \
    --enable-libzimg \
    --enable-vapoursynth \
    --enable-nonfree && \
    make -j`nproc` && \
    make install

FROM ffmpeg AS ffms2
RUN git clone https://github.com/FFMS/ffms2.git --depth 1 /ffms2 && mkdir -p /ffms2/src/config
WORKDIR /ffms2/
RUN autoreconf -fiv && \
    ./configure --enable-shared  && \
    make

# Vship GPU metrics (CVVDP, Butteraugli, SSIMULACRA2). FFVship decodes through
# the FFMS2/FFmpeg built above. Each backend has an isolated library because
# upstream uses the same libvship.so name for all three. Executables use RPATH
# so the runtime LD_LIBRARY_PATH cannot select the default Vulkan library.
FROM ffms2 AS vship-source
ARG VSHIP_VERSION=5.1.2
RUN --mount=type=cache,target=/var/cache/apt,sharing=locked \
    --mount=type=cache,target=/var/lib/apt,sharing=locked \
    apt-get update && apt-get install -y patchelf && \
    make -C /ffms2 install && \
    git clone --depth=1 --branch "v${VSHIP_VERSION}" https://codeberg.org/Line-fr/Vship.git /vship
WORKDIR /vship

# The SPIR-V shaders ship prebuilt, so slangc is not needed.
FROM vship-source AS vship-vulkan
RUN --mount=type=cache,target=/var/cache/apt,sharing=locked \
    --mount=type=cache,target=/var/lib/apt,sharing=locked \
    apt-get update && apt-get install -y clang libvulkan-dev
RUN make build BACKEND=Vulkan CXX=clang++ && \
    make buildFFVSHIP BACKEND=Vulkan CXX=clang++ && \
    make install BACKEND=Vulkan PREFIX=/usr/local DESTDIR=/out && \
    mkdir -p /out/usr/local/lib/vship/vulkan && \
    mv /out/usr/local/lib/libvship.so /out/usr/local/lib/vship/vulkan/libvship.so && \
    ln -s vship/vulkan/libvship.so /out/usr/local/lib/libvship.so && \
    patchelf --force-rpath --set-rpath '$ORIGIN/../lib/vship/vulkan:/usr/local/lib' /out/usr/local/bin/FFVship && \
    cp -a /usr/local/lib/libffms2.so* /out/usr/local/lib/

# libvship for CUDA is built with CUDA 12, not 13: CUDA 13 needs an NVIDIA
# driver >= 580 and fails with cudaErrorInsufficientDriver on older ones, such
# as Debian 13's 550. Through CUDA minor-version compatibility, a CUDA 12.9
# build runs on drivers >= 525.60.13, and -arch=all embeds native code for
# every GPU from Maxwell to Blackwell, so older drivers need no PTX JIT.
# NVIDIA publishes CUDA 12 only for Debian 12, whose glibc also predates the
# 2.41 math declarations that conflict with CUDA 12.9's headers. cudart is
# linked statically, so the library needs only the driver's libcuda.
FROM debian:bookworm-slim@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e AS vship-cuda-lib
ARG VSHIP_VERSION=5.1.2
ENV PATH="/usr/local/cuda/bin:${PATH}"
RUN --mount=type=cache,target=/var/cache/apt,sharing=locked \
    --mount=type=cache,target=/var/lib/apt,sharing=locked \
    apt-get update && apt-get install -y ca-certificates git wget && \
    wget -qO /tmp/cuda-keyring.deb \
        https://developer.download.nvidia.com/compute/cuda/repos/debian12/x86_64/cuda-keyring_1.1-1_all.deb && \
    dpkg -i /tmp/cuda-keyring.deb && \
    rm /tmp/cuda-keyring.deb && \
    apt-get update && apt-get install -y cuda-minimal-build-12-9
RUN git clone --depth=1 --branch "v${VSHIP_VERSION}" https://codeberg.org/Line-fr/Vship.git /vship
WORKDIR /vship
RUN make build BACKEND=Cuda ARCH=all CXXFLAGS= && \
    ! readelf -d libvship.so | grep -q 'libcudart'

FROM vship-source AS vship-cuda
COPY --from=vship-cuda-lib /vship/libvship.so /vship/libvship.so
RUN make buildFFVSHIP BACKEND=Cuda CXX=g++ CXXFLAGS=-march=x86-64-v3 && \
    mkdir -p /out/usr/local/bin /out/usr/local/lib/vship/cuda && \
    cp libvship.so /out/usr/local/lib/vship/cuda/ && \
    cp FFVship /out/usr/local/bin/FFVship-cuda && \
    patchelf --force-rpath --set-rpath '$ORIGIN/../lib/vship/cuda:/usr/local/lib' /out/usr/local/bin/FFVship-cuda && \
    cp -a /usr/local/lib/libffms2.so* /out/usr/local/lib/

FROM vship-source AS vship-hip
ENV PATH="/opt/rocm/bin:${PATH}"
RUN --mount=type=cache,target=/var/cache/apt,sharing=locked \
    --mount=type=cache,target=/var/lib/apt,sharing=locked \
    apt-get update && apt-get install -y hip-dev hipcc rocm-device-libs
RUN make build BACKEND=HIP ARCH=all CXXFLAGS= && \
    make buildFFVSHIP BACKEND=HIP CXX=g++ CXXFLAGS=-march=x86-64-v3 && \
    mkdir -p /out/usr/local/bin /out/usr/local/lib/vship/hip && \
    cp libvship.so /out/usr/local/lib/vship/hip/ && \
    cp FFVship /out/usr/local/bin/FFVship-hip && \
    patchelf --set-rpath /opt/rocm/lib /out/usr/local/lib/vship/hip/libvship.so && \
    patchelf --force-rpath --set-rpath '$ORIGIN/../lib/vship/hip:/usr/local/lib:/opt/rocm/lib' /out/usr/local/bin/FFVship-hip && \
    cp -a /usr/local/lib/libffms2.so* /out/usr/local/lib/

FROM ffmpeg AS lsmash
RUN git clone https://github.com/dwbuiten/obuparse --depth 1 /obuparse
WORKDIR /obuparse
RUN make && \
    make install

RUN git clone https://github.com/vimeo/l-smash --depth 1 /lsmash
WORKDIR /lsmash
RUN ./configure --enable-shared && \
    make && \
    make install

RUN git init /lsmash-plugin && \
    git -C /lsmash-plugin remote add origin https://github.com/HomeOfAviSynthPlusEvolution/L-SMASH-Works.git && \
    git -C /lsmash-plugin fetch --depth 1 origin 7e63c8400a252f4dbbeea80cc3bfec895abf12cf && \
    git -C /lsmash-plugin checkout FETCH_HEAD && \
    mkdir -p /lsmash-plugin/build-vapoursynth /lsmash-plugin/build-avisynth
# Upstream L-SMASH-Works targets its own FFmpeg 8 fork and declines patches for
# vanilla FFmpeg 9, which removed AVCodec.pix_fmts and AVCodecParser.split.
# An AVCConfigurationRecord (extradata[0] == 1) already implies its SPS has no
# start code, so dropping the split test keeps the h264_mp4toannexb selection.
RUN printf '%s\n' \
    'import pathlib, re' \
    'p = pathlib.Path("/lsmash-plugin/common/lwlibav_video.c")' \
    'src = p.read_text()' \
    'old = "    if (codec->pix_fmts)\n        codecpar->format = (int)avcodec_find_best_pix_fmt_of_list(codec->pix_fmts, pix_fmt, 1, NULL);"' \
    'new = "    const enum AVPixelFormat* pix_fmts = NULL;\n    if (avcodec_get_supported_config(NULL, codec, AV_CODEC_CONFIG_PIX_FORMAT, 0, (const void**)&pix_fmts, NULL) >= 0 && pix_fmts)\n        codecpar->format = (int)avcodec_find_best_pix_fmt_of_list(pix_fmts, pix_fmt, 1, NULL);"' \
    'assert old in src, "lwlibav_video.c pix_fmts block not found"' \
    'p.write_text(src.replace(old, new, 1))' \
    'p = pathlib.Path("/lsmash-plugin/common/lwindex.c")' \
    'src = p.read_text()' \
    'old = "                && helper->parser_ctx->parser && helper->parser_ctx->parser->split\n                && helper->parser_ctx->parser->split(helper->codec_ctx, codecpar->extradata + 8, codecpar->extradata_size - 8) <= 0) {"' \
    'assert old in src, "lwindex.c H264 split condition not found"' \
    'src = src.replace(old, "                && helper->parser_ctx->parser) {", 1)' \
    'pat = r"if \(parser_ctx->parser->split\) \{.*?\} else if \(helper->bsf && ctx->codec_id == AV_CODEC_ID_AAC\)"' \
    'match = re.search(pat, src, flags=re.S)' \
    'assert match and len(match.group(0)) < 2000, "lwindex.c append_extradata split block out of bounds"' \
    'src, n2 = re.subn(pat, "if (helper->bsf && ctx->codec_id == AV_CODEC_ID_AAC)", src, count=1, flags=re.S)' \
    'assert n2 == 1, "lwindex.c append_extradata split block not found"' \
    'p.write_text(src)' \
    | python3 -
WORKDIR /lsmash-plugin/build-vapoursynth
RUN meson "../VapourSynth" && \
    ninja && \
    ninja install

FROM runtime
ARG UID=1000
ARG GID=1000
WORKDIR /sav1n

COPY --from=vapoursynth /usr/local/lib/*.so* /usr/local/lib/
COPY --from=vapoursynth /usr/local/lib/python3.13/dist-packages /usr/local/lib/python3.13/dist-packages

COPY --from=vapoursynth /usr/local/bin/vspipe /usr/local/bin/
COPY --from=vpx /usr/local/bin/vpxenc /usr/local/bin/
COPY --from=x265 /usr/local/bin/x265 /usr/local/bin/
COPY --from=x265 /usr/local/lib/libx265.so* /usr/local/lib/
COPY --from=vmaf /vmaf/vmaf-3.2.1/model/vmaf_v0.6.1.json /usr/local/share/model/
COPY --from=aom /usr/local/bin/aomenc /usr/local/bin/
COPY --from=ffmpeg /usr/local/bin/ffmpeg /usr/local/bin/
COPY --from=ffmpeg /usr/local/bin/ffprobe /usr/local/bin/
COPY --from=ffmpeg /usr/local/lib/*.so* /usr/local/lib/
COPY --from=ffmpeg /usr/local/lib/x86_64-linux-gnu/*.so* /usr/local/lib/x86_64-linux-gnu/
COPY --from=ffms2 /ffms2/src/core/.libs/libffms2.so /usr/local/lib/vapoursynth/
COPY --from=lsmash /usr/local/lib/*.so* /usr/local/lib/
COPY --from=lsmash /usr/local/lib/vapoursynth /usr/local/lib/vapoursynth/
COPY --from=havsfunc /usr/local/lib/python3.13/dist-packages/*.py /usr/local/lib/python3.13/dist-packages/
COPY --from=havsfunc /usr/local/lib/python3.13/dist-packages/vsutil/ /usr/local/lib/python3.13/dist-packages/vsutil/
COPY --from=havsfunc /vspython/ /usr/local/lib/python3.13/dist-packages/
COPY --from=havsfunc /usr/local/lib/vapoursynth /usr/local/lib/vapoursynth/
COPY --from=znedi3 /znedi3/nnedi3_weights.bin /usr/local/share/nnedi3/
COPY --from=nnedi3cl /usr/local/share/NNEDI3CL/nnedi3_weights.bin /usr/local/share/NNEDI3CL/
COPY --from=miscfilters /vs-misc/build/libmiscfilters.so /usr/local/lib/vapoursynth/
COPY --from=removegrain /removegrain/build/libremovegrain.so /usr/local/lib/vapoursynth/
COPY --from=vivtc /vivtc/build/*.so /usr/local/lib/vapoursynth/

COPY --from=rustbuild /sav1n/target/release/sav1n .
# FFVship, all libvship backends and the versioned FFMS2 library. The default
# libvship and VapourSynth plugin remain the Vulkan build.
COPY --from=vship-vulkan /out/usr/local/ /usr/local/
COPY --from=vship-cuda /out/usr/local/ /usr/local/
COPY --from=vship-hip /out/usr/local/ /usr/local/

# Put sav1n and the locally built tools ahead of distro binaries.
ENV PATH="/sav1n:/usr/local/bin:${PATH}"
ENV PYTHONPATH=/usr/local/lib/python3.13/dist-packages
ENV VAPOURSYNTH_EXTRA_PLUGIN_PATH=/usr/local/lib/vapoursynth
ENV XDG_CONFIG_HOME=/etc/xdg
RUN x265 --version 2>&1 | grep -q 'HEVC encoder version 4.3' && \
    ffmpeg -version | grep -q '^ffmpeg version n9.1 ' && \
    ffmpeg -v error -f lavfi -i 'color=s=64x64,format=yuv420p10le' \
        -frames:v 1 -c:v libx265 -preset ultrafast -x265-params pools=none:log-level=error -f null - && \
    ffmpeg -v error -f lavfi -i 'testsrc2=size=64x64:duration=0.4:rate=10' \
        -pix_fmt yuv420p10le -strict -1 -f yuv4mpegpipe /tmp/x265-smoke.y4m && \
    x265 --y4m --crf 28 --preset ultrafast --pools none --output-depth 10 \
        --no-progress --log-level error --output /tmp/x265-smoke.hevc /tmp/x265-smoke.y4m && \
    ffprobe -v error -select_streams v:0 \
        -show_entries stream=codec_name,pix_fmt \
        -of csv=p=0 /tmp/x265-smoke.hevc | grep -q '^hevc,yuv420p10le$' && \
    rm /tmp/x265-smoke.y4m /tmp/x265-smoke.hevc
# Metric computation needs a GPU at run time; at build time only verify that
# each executable loads its own backend and FFMS2.
RUN for executable in FFVship FFVship-cuda FFVship-hip; do \
        ldd "/usr/local/bin/$executable" | grep -E 'lib(vship|ffms2)' && \
        ! ldd "/usr/local/bin/$executable" | grep -q 'not found' || exit 1; \
    done && \
    FFVship --version | tee /dev/stderr | grep -q '^Vulkan version$' && \
    FFVship-cuda --version | tee /dev/stderr | grep -q '^Cuda version$' && \
    FFVship-hip --version | tee /dev/stderr | grep -q '^HIP version$'
RUN printf '%s\n' \
    '#!/bin/sh' \
    'exec python3 -m vapoursynth "$@"' \
    > /usr/local/bin/vapoursynth && \
    chmod +x /usr/local/bin/vapoursynth && \
    python3 -m vapoursynth config && \
    vspipe --version 2>&1 | grep -q 'Core R82' && \
    python3 -c 'import vapoursynth as vs; assert hasattr(vs.core, "lsmas") and hasattr(vs.core, "ffms2")'
RUN ffmpeg -v error -f lavfi -i 'testsrc2=size=64x64:duration=1:rate=10' \
        -c:v libx265 -pix_fmt yuv420p10le -preset ultrafast \
        -x265-params pools=none:log-level=error /tmp/source-smoke.mp4 && \
    printf '%s\n' \
        'import vapoursynth as vs' \
        'lsmas = vs.core.lsmas.LWLibavSource("/tmp/source-smoke.mp4", cache=0)' \
        'ffms2 = vs.core.ffms2.Source("/tmp/source-smoke.mp4", cache=False)' \
        'assert lsmas.num_frames == ffms2.num_frames == 10, (lsmas.num_frames, ffms2.num_frames)' \
        'assert (lsmas.width, lsmas.height) == (ffms2.width, ffms2.height) == (64, 64)' \
        'assert bytes(lsmas.get_frame(9)[0]) == bytes(ffms2.get_frame(9)[0])' \
        'assert bytes(lsmas.get_frame(0)[0]) == bytes(ffms2.get_frame(0)[0])' \
        | python3 - && \
    rm /tmp/source-smoke.mp4
RUN mkdir -p /etc/OpenCL/vendors && \
    echo "libnvidia-opencl.so.1" > /etc/OpenCL/vendors/nvidia.icd
ENV NVIDIA_VISIBLE_DEVICES=all
# NVIDIA CUDA needs "compute"; Vulkan also needs "graphics" so the container
# toolkit injects the driver's Vulkan ICD. AMD/Intel Vulkan uses Mesa via
# /dev/dri, and AMD HIP additionally needs /dev/kfd.
ENV NVIDIA_DRIVER_CAPABILITIES=compute,utility,graphics
WORKDIR /video
RUN (getent group "$GID" > /dev/null || groupadd --gid "$GID" sav1n) && \
    useradd --non-unique --uid "$UID" --gid "$GID" --create-home --shell /bin/bash sav1n && \
    chown "$UID:$GID" /video
ENV HOME=/home/sav1n
USER sav1n
ENTRYPOINT ["sav1n"]
