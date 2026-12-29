/*
 * SPDX-FileCopyrightText: The PenguinOS Project
 * SPDX-License-Identifier: Apache-2.0
 */

#define LOG_TAG "GnssAidl"

#include "HelperPath.h"

#include <android/apexsupport.h>
#include <log/log.h>

#include <string>

namespace aidl::android::hardware::gnss {

namespace {

constexpr char kHelperName[] = "kona-gnss";
constexpr char kFallbackApexName[] = "com.android.hardware.gnss";

std::string ResolveHelperPath() {
    AApexInfo* apex_info = nullptr;
    if (AApexInfo_create(&apex_info) == AAPEXINFO_OK && apex_info != nullptr) {
        std::string path =
                std::string("/apex/") + AApexInfo_getName(apex_info) + "/bin/" + kHelperName;
        AApexInfo_destroy(apex_info);
        return path;
    }
    ALOGW("not running from an APEX; using /apex/%s/bin/%s", kFallbackApexName, kHelperName);
    return std::string("/apex/") + kFallbackApexName + "/bin/" + kHelperName;
}

}  // namespace

const char* HelperPath() {
    static const std::string path = ResolveHelperPath();
    return path.c_str();
}

}  // namespace aidl::android::hardware::gnss
