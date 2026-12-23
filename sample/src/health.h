#pragma once

class Health {
public:
	explicit Health(int max_value);
	void damage(int amount);
	int current() const;

private:
	int value;
};
