#include "health.h"

Health::Health(int max_value) : value(max_value) {
}

void Health::damage(int amount) {
	value -= amount;
}

int Health::current() const {
	return value;
}
