//
// SPDX-FileCopyrightText: The LineageOS Project
// SPDX-License-Identifier: Apache-2.0
//

#pragma once

#include <cstdint>
#include <cstring>
#include <optional>
#include <type_traits>
#include <vector>

namespace aidl::android::hardware::gnss {

// A QMI message as sent over QRTR: a header (type, transaction, message ID,
// length) and type-length-value elements, all little endian like the CPUs
// this runs on.
class QmiMessage {
  public:
    enum class Type : uint8_t { kRequest = 0, kResponse = 2, kIndication = 4 };

    QmiMessage(Type type, uint16_t transaction, uint16_t id)
        : type_(type), transaction_(transaction), id_(id) {}

    // nullopt if `data` is no well-formed message.
    static std::optional<QmiMessage> Parse(const uint8_t* data, size_t size) {
        if (size < kHeaderSize) return std::nullopt;
        QmiMessage message(static_cast<Type>(data[0]), Load<uint16_t>(data + 1),
                           Load<uint16_t>(data + 3));
        if (Load<uint16_t>(data + 5) != size - kHeaderSize) return std::nullopt;
        for (size_t at = kHeaderSize; at < size;) {
            if (size - at < kElementHeaderSize) return std::nullopt;
            const size_t length = Load<uint16_t>(data + at + 1);
            if (size - at - kElementHeaderSize < length) return std::nullopt;
            at += kElementHeaderSize + length;
        }
        message.elements_.assign(data + kHeaderSize, data + size);
        return message;
    }

    std::vector<uint8_t> Serialize() const {
        std::vector<uint8_t> data;
        data.push_back(static_cast<uint8_t>(type_));
        Append(&data, transaction_);
        Append(&data, id_);
        Append(&data, static_cast<uint16_t>(elements_.size()));
        data.insert(data.end(), elements_.begin(), elements_.end());
        return data;
    }

    template <typename T>
    QmiMessage& Add(uint8_t tag, T value) {
        elements_.push_back(tag);
        Append(&elements_, static_cast<uint16_t>(sizeof(T)));
        Append(&elements_, value);
        return *this;
    }

    Type type() const { return type_; }
    uint16_t id() const { return id_; }

    // The bytes of an element.
    std::optional<std::vector<uint8_t>> Bytes(uint8_t tag) const {
        for (size_t at = 0; at < elements_.size();) {
            const size_t length = Load<uint16_t>(&elements_[at + 1]);
            const auto begin = elements_.begin() + at + kElementHeaderSize;
            if (elements_[at] == tag) return std::vector<uint8_t>(begin, begin + length);
            at += kElementHeaderSize + length;
        }
        return std::nullopt;
    }

    // An element that is a single number.
    template <typename T>
    std::optional<T> Get(uint8_t tag) const {
        const auto bytes = Bytes(tag);
        if (!bytes.has_value() || bytes->size() != sizeof(T)) return std::nullopt;
        return Load<T>(bytes->data());
    }

    template <typename T>
    static T Load(const uint8_t* data) {
        static_assert(std::is_arithmetic_v<T>);
        T value;
        memcpy(&value, data, sizeof(value));
        return value;
    }

  private:
    static constexpr size_t kHeaderSize = 7;
    static constexpr size_t kElementHeaderSize = 3;

    template <typename T>
    static void Append(std::vector<uint8_t>* data, T value) {
        static_assert(std::is_arithmetic_v<T>);
        const auto* bytes = reinterpret_cast<const uint8_t*>(&value);
        data->insert(data->end(), bytes, bytes + sizeof(value));
    }

    Type type_;
    uint16_t transaction_;
    uint16_t id_;
    std::vector<uint8_t> elements_;
};

}  // namespace aidl::android::hardware::gnss
